//! terminalContrib/links: Cmd+click (Ctrl+click off macOS; the `editor.multiCursorModifier` opposite) on a URL or a file path in the
//! terminal opens it, URLs through terminalUriLinkDetector.ts and paths with their line and column suffix through
//! terminalLocalLinkDetector.ts. Links are read from the whole wrapped line; the hovered link is underlined while
//! the modifier is down and shows terminalLinkManager.ts's hover ("Follow link (cmd + click)"). Links of
//! `window.registerTerminalLinkProvider` come first: `_registerStandardLinkProviders` registers them before the
//! builtin detectors, and xterm takes the first provider's link at the pointer. An OSC 8 link comes before them all:
//! xterm registers its `OscLinkProvider` when the terminal is made.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use config::uri::Uri;
use ghostty_vt::{Column, Flags, Line, Point};
use gpui::{Bounds, Context, Modifiers, Window, point, px, size};
use serde_json::{Value, json};

use super::Workbench;
use super::hover::{HoverContent, HoverOptions};
use super::opener::{ContributedOpeners, OpenOptions, Target};
use super::terminal_view::grid;
use super::model_events::Cursor;
use crate::editor::Reveal;
use crate::editor::marker_decorations::validate;
use crate::editor::{Selection, VerticalReveal};
use crate::keybindings::{OS, Os, ctrl_cmd};
use crate::link_computer::compute_links;
use crate::notifications::Severity;
use crate::terminal::link_parsing::{detect_links, get_link_suffix};
use crate::workbench::editor_options::MULTI_CURSOR_MODIFIER;

/// The element id name of a terminal link's hover.
pub(super) const TERMINAL_LINK_HOVER: &str = "terminal-link";

/// What a click in the terminal opens.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum TerminalLink {
    Url(String),
    /// The target of an OSC 8 link: any scheme, behind any text.
    Osc(String),
    File { path: PathBuf, line: Option<u32>, column: Option<u32> },
    /// mainThreadTerminalService.ts `ExtensionTerminalLinkProvider`: activating calls `$activateLink`.
    Extension { instance: u32, id: u64, text: String, label: Option<String> },
}

/// terminalExternalLinkDetector.ts `maxLinkLength`: longer lines are not sent to the extensions.
const MAX_EXTENSION_LINE_LENGTH: usize = 2000;

/// The cells an OSC 8 link covers on each side of the pointer: a program can link a whole scrollback, and the walk
/// runs on each mouse move.
const MAX_OSC_LINK_CELLS: usize = 2048;

const ALLOWED_LINK_SCHEMES: &str = "terminal.integrated.allowedLinkSchemes";

/// `$startLinkProvider` and the links the host answered `$provideLinks` with.
#[derive(Default)]
pub(super) struct ExtensionLinks {
    pub started: bool,
    /// Per instance, the last line asked about; its links once the host answered.
    lines: HashMap<u32, (String, Option<Vec<ProvidedLink>>)>,
    /// The cell under the pointer, hovered again when an answer arrives.
    pointer: Option<(u32, i32, usize)>,
}

/// `ITerminalLinkDto`: `start` and `length` count UTF-16 code units of the line.
#[derive(Clone, Debug, PartialEq)]
struct ProvidedLink {
    id: u64,
    start: usize,
    length: usize,
    label: Option<String>,
}

/// The link under the pointer: its instance and the cells it covers (grid line, column).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct HoveredLink {
    pub id: u32,
    pub cells: Vec<(i32, usize)>,
    link: TerminalLink,
}

impl Workbench {
    /// `TerminalLinkManager` activation: opens the link under `row` and `column`; false when there is none.
    pub(super) fn open_terminal_link(&mut self, id: u32, row: i32, column: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(hovered) = self.terminal_link_at(id, row, column) else { return false };
        self.activate_terminal_link(hovered.link, window, cx);
        true
    }

    pub(super) fn activate_terminal_link(&mut self, link: TerminalLink, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_view.opening_link = None;
        self.terminal_view.link_activations += 1;
        match link {
            TerminalLink::Url(url) => cx.open_url(&url),
            TerminalLink::Osc(uri) => self.activate_osc_link(uri, window, cx),
            TerminalLink::File { path, line, column } => self.open_terminal_file_link(path, line, column, window, cx),
            TerminalLink::Extension { instance, id, .. } => self.host.send("ExtHostTerminalService", "$activateLink", vec![json!(instance), json!(id)]),
        }
    }

    /// terminalLinkManager.ts `linkHandler.activate`: a scheme outside `terminal.integrated.allowedLinkSchemes` asks
    /// first, because the text on the screen does not show it.
    fn activate_osc_link(&mut self, uri: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((scheme, rest)) = uri.split_once(':') else {
            eprintln!("[terminal] could not find scheme in link {uri:?}");
            return;
        };
        // The checks here and in the opener compare lowercase schemes; the system opener takes any case.
        let scheme = scheme.to_ascii_lowercase();
        let uri = format!("{scheme}:{rest}");
        let allowed = self.setting(ALLOWED_LINK_SCHEMES).as_array().cloned().unwrap_or_default();
        if allowed.iter().any(|allowed| *allowed == scheme) {
            return self.open_osc_link(uri, window, cx);
        }
        let message = crate::nls::localize_args("vs/workbench/contrib/terminalContrib/links/browser/terminalLinkManager#scheme", "Opening URIs can be insecure, do you want to allow opening links with the scheme {0}?", &[&scheme]);
        let allow = crate::nls::localize_args("vs/workbench/contrib/terminalContrib/links/browser/terminalLinkManager#allow", "Allow {0}", &[&scheme]);
        let answer = self.prompt_notification(Severity::Warning, message, &[&allow]);
        let activation = self.terminal_view.link_activations;
        cx.notify();
        cx.spawn_in(window, async move |workbench, cx| {
            if answer.await != Ok(Ok(json!(0))) {
                return;
            }
            let _ = workbench.update_in(cx, |workbench, window, cx| {
                let mut allowed = workbench.setting(ALLOWED_LINK_SCHEMES).as_array().cloned().unwrap_or_default();
                allowed.push(json!(scheme));
                workbench.update_setting(ALLOWED_LINK_SCHEMES, Value::Array(allowed));
                // The last click wins: a link activated while the prompt waited is not opened over.
                if workbench.terminal_view.link_activations == activation {
                    workbench.open_osc_link(uri, window, cx);
                }
            });
        })
        .detach();
    }

    /// terminalLinkOpeners.ts `TerminalUrlLinkOpener.open`: a file or folder opens in the workbench, another scheme goes
    /// to the opener service with its raw text. Upstream gives a `file` target it cannot read to the system, which
    /// starts an application without a question; here it warns (port/notes.md "OSC 8 links").
    fn open_osc_link(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let uri = match Uri::parse(&text) {
            Ok(uri) => uri,
            Err(error) => {
                self.notify_error(error);
                return cx.notify();
            }
        };
        if uri.scheme == "file" {
            let local = Uri { authority: if uri.authority.eq_ignore_ascii_case("localhost") { String::new() } else { uri.authority.clone() }, ..uri };
            return self.open_osc_file_link(text, local, window, cx);
        }
        let options = OpenOptions { open_external: true, contributed_openers: ContributedOpeners::Any, ..OpenOptions::default() };
        drop(self.open_link(Target::Text(text), options, window, cx));
    }

    /// terminalLinkOpeners.ts `_openFileSchemeLink`: the `stat` waits off the main thread, as a stalled mount can hold it.
    /// A link activated meanwhile cancels this one, which would open over it.
    fn open_osc_file_link(&mut self, text: String, local: Uri, window: &mut Window, cx: &mut Context<Self>) {
        let path = PathBuf::from(local.fs_path());
        let stat = files::unc::is_unc_access_allowed(&path).then(|| {
            let path = path.clone();
            cx.background_executor().spawn(async move { std::fs::metadata(path).ok() })
        });
        self.terminal_view.opening_link = Some(cx.spawn_in(window, async move |workbench, cx| {
            let stat = match stat {
                Some(stat) => stat.await,
                None => None,
            };
            let _ = workbench.update_in(cx, |workbench, window, cx| match stat {
                Some(stat) if stat.is_file() => {
                    let (line, column) = get_link_suffix(&text).map_or((None, None), |suffix| (suffix.row, suffix.col));
                    workbench.open_terminal_file_link(path, line, column, window, cx);
                }
                Some(stat) if stat.is_dir() => {
                    if workbench.workspace().is_some_and(|workspace| workspace.folders.iter().any(|folder| folder.holds_file(&path))) {
                        workbench.execute_command("workbench.view.explorer", Vec::new(), window, cx);
                        workbench.select_explorer_item(&path, window, cx);
                    } else {
                        workbench.execute_command("vscode.openFolder", vec![local.to_json(), json!({ "forceNewWindow": true })], window, cx);
                    }
                }
                _ => {
                    let message = crate::nls::localize_args("vs/workbench/browser/parts/editor/editorPanes#editorOpenErrorDialog", "Unable to open '{0}'", &[&path.display().to_string()]);
                    workbench.notify_warning(message);
                    cx.notify();
                }
            });
        }));
    }

    /// The link at a viewport row and column, as the screen shows it. While DEC 2026 holds a frame, the terminal has the
    /// cells of the next one: the hovered OSC 8 link stays, and only a wrapped line the program left alone gives a text link.
    fn terminal_link_at(&self, id: u32, row: i32, column: usize) -> Option<HoveredLink> {
        let instance = self.terminal_view.instance(id)?;
        if !(0..instance.term.screen_lines() as i32).contains(&row) {
            return None;
        }
        let line = row - instance.term.display_offset() as i32;
        let held_row = instance.term.held_row(row as usize);
        let held = held_row.is_some();
        if held
            && let Some(hovered) = self.terminal_view.hovered_link.as_ref().filter(|link| link.id == id && matches!(link.link, TerminalLink::Osc(_)))
            && hovered.cells.contains(&(row - self.terminal_view.hovered_link_offset, column))
        {
            return Some(hovered.clone());
        }
        // The pointer's row first: it is one row, the wrapped line below can reach over the whole scrollback.
        if held_row.is_some_and(|shown| *shown != instance.term.row(Line(line)) || instance.term.hyperlink(Point::new(Line(line), Column(column))).is_some()) {
            return None;
        }
        if let Some((uri, cells)) = osc_link_at(&instance.term, line, column) {
            return Some(HoveredLink { id, cells, link: TerminalLink::Osc(uri) });
        }
        let mut link_line = TerminalLinkLine::from_terminal(&instance.term, line);
        if held && !link_line.is_shown(&instance.term) {
            return None;
        }
        let pointer = BufferCellPosition { x: column + 1, y: line + 1 };
        match self.terminal_view.extension_links.lines.get(&id) {
            // xterm waits for the extension provider before it takes a builtin link.
            Some((asked, None)) if *asked == link_line.text => return None,
            Some((asked, Some(links))) if *asked == link_line.text => {
                if let Some((link, range)) = provided_link_at(id, &mut link_line, links, pointer) {
                    return Some(HoveredLink { id, cells: link_line.cells_in_range(range), link });
                }
            }
            _ => {}
        }
        let cwd = instance.shell_integration.cwd().map(PathBuf::from).unwrap_or_else(|| instance.launch.cwd.clone());
        let home = std::env::home_dir();
        let (link, range) = link_at(&mut link_line, pointer, &cwd, home.as_deref())?;
        Some(HoveredLink { id, cells: link_line.cells_in_range(range), link })
    }

    /// `TerminalLink` hover: the link under the pointer, its hover after the delay; the underline follows the
    /// link modifier (`_isLinkActivationModifierDown`).
    pub(super) fn terminal_link_hover(&mut self, id: u32, row: i32, column: usize, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_view.link_modifier = self.terminal_link_modifier(modifiers);
        self.terminal_view.extension_links.pointer = Some((id, row, column));
        self.ask_extension_links(id, row, window, cx);
        self.show_terminal_link_hover(id, row, column, window, cx);
    }

    /// terminalExternalLinkDetector.ts `detect`: the wrapped line under `row` goes to `$provideLinks` once; the
    /// answer hovers the pointer's cell again.
    fn ask_extension_links(&mut self, id: u32, row: i32, window: &mut Window, cx: &mut Context<Self>) {
        if !self.terminal_view.extension_links.started {
            return;
        }
        let Some(instance) = self.terminal_view.instance(id) else { return };
        if !(0..instance.term.screen_lines() as i32).contains(&row) {
            return;
        }
        let line_text = TerminalLinkLine::from_terminal(&instance.term, row - instance.term.display_offset() as i32).text;
        if line_text.is_empty() || line_text.encode_utf16().count() > MAX_EXTENSION_LINE_LENGTH {
            return;
        }
        let lines = &mut self.terminal_view.extension_links.lines;
        if lines.get(&id).is_some_and(|(asked, _)| *asked == line_text) {
            return;
        }
        let answer = self.host.call("ExtHostTerminalService", "$provideLinks", vec![json!(id), json!(line_text)]);
        lines.insert(id, (line_text.clone(), None));
        cx.spawn_in(window, async move |workbench, cx| {
            let links = match answer.await {
                Ok(Ok(Value::Array(links))) => links.iter().filter_map(provided_link).collect(),
                _ => Vec::new(),
            };
            let _ = workbench.update_in(cx, |workbench, window, cx| {
                let extension_links = &mut workbench.terminal_view.extension_links;
                let Some(entry) = extension_links.lines.get_mut(&id).filter(|(asked, _)| *asked == line_text) else { return };
                entry.1 = Some(links);
                // An OSC 8 link comes before the links of the extensions.
                if matches!(&workbench.terminal_view.hovered_link, Some(HoveredLink { link: TerminalLink::Osc(_), .. })) {
                    return;
                }
                if let Some((id, row, column)) = extension_links.pointer {
                    workbench.terminal_view.hovered_link = None;
                    workbench.show_terminal_link_hover(id, row, column, window, cx);
                }
            });
        })
        .detach();
    }

    /// `clearActiveLinkHover` on xterm's `onScroll` and `onRender`: the hover goes once the screen shows its link in
    /// other cells or not at all. Upstream drops it on every render of its rows, which a program that redraws an
    /// unchanged link would repeat all the time.
    pub(super) fn drop_stale_osc_link(&mut self, id: u32, cx: &mut Context<Self>) {
        let Some(HoveredLink { cells, link: TerminalLink::Osc(uri), .. }) = self.terminal_view.hovered_link.as_ref().filter(|link| link.id == id) else { return };
        let Some(term) = self.terminal_view.instance(id).map(|instance| &instance.term) else { return };
        let (offset, hover_offset) = (term.display_offset() as i32, self.terminal_view.hovered_link_offset);
        let current = self.terminal_view.extension_links.pointer.filter(|&(pointer, row, _)| pointer == id && (0..term.screen_lines() as i32).contains(&row)).and_then(|(_, row, column)| osc_link_at(term, row - offset, column));
        // Output under a view scrolled up gives the cells another line, and leaves them where they are on the screen.
        let in_place = current.filter(|(target, now)| target == uri && now.iter().map(|cell| (cell.0 + offset, cell.1)).eq(cells.iter().map(|cell| (cell.0 + hover_offset, cell.1))));
        if let Some((_, now)) = in_place {
            self.terminal_view.hovered_link_offset = offset;
            self.terminal_view.hovered_link.as_mut().expect("checked above").cells = now;
            return;
        }
        self.clear_terminal_link_hover(cx);
    }

    /// `clearActiveLinkHover`: the underline and the hover go at once.
    pub(super) fn clear_terminal_link_hover(&mut self, cx: &mut Context<Self>) {
        self.terminal_view.hovered_link = None;
        self.dispose_terminal_link_hover(cx);
        cx.notify();
    }

    fn show_terminal_link_hover(&mut self, id: u32, row: i32, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let hovered = self.terminal_link_at(id, row, column);
        if hovered == self.terminal_view.hovered_link {
            return;
        }
        self.terminal_view.hovered_link = hovered.clone();
        cx.notify();
        let Some(hovered) = hovered else {
            self.leave_hover_target(cx);
            return;
        };
        let (Some(pane), Some(metrics)) = (self.terminal_view.pane_bounds.get(&id).copied(), self.terminal_view.metrics.clone()) else { return };
        let (first, last) = (hovered.cells[0], *hovered.cells.last().expect("a link covers a cell"));
        let Some(instance) = self.terminal_view.instance(id) else { return };
        let origin = grid::grid_origin(pane, instance);
        let offset = instance.term.display_offset() as i32;
        self.terminal_view.hovered_link_offset = offset;
        let cell = |(line, column): (i32, usize)| point(origin.x + px(column as f32 * metrics.cell_width), origin.y + px((line + offset) as f32 * metrics.cell_height));
        let top_left = cell(if first.0 == last.0 { first } else { (first.0, 0) });
        let bottom_right = cell((last.0, last.1 + 1)) + point(px(0.), px(metrics.cell_height));
        let bounds = Bounds { origin: top_left, size: size(bottom_right.x - top_left.x, bottom_right.y - top_left.y) };
        let markdown = self.terminal_link_hover_text(&hovered);
        // Trusted as upstream: the hover's link handler activates `link_in_hover` and never opens the href.
        self.terminal_view.link_in_hover = Some(hovered.link);
        self.show_managed_hover((TERMINAL_LINK_HOVER, (hovered.cells[0].0 as usize).wrapping_mul(10_000).wrapping_add(hovered.cells[0].1)), HoverContent::Markdown(serde_json::json!({ "value": markdown, "isTrusted": true })), HoverOptions::element(), bounds, window, cx);
    }

    /// `modifierDownCallback` and `modifierUpCallback`: the hovered link's underline follows the modifier.
    pub(super) fn terminal_link_modifiers_changed(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        let down = self.terminal_link_modifier(modifiers);
        if down != self.terminal_view.link_modifier {
            self.terminal_view.link_modifier = down;
            if self.terminal_view.hovered_link.is_some() {
                cx.notify();
            }
        }
    }

    pub(super) fn terminal_link_modifier(&self, modifiers: Modifiers) -> bool {
        // `editor.multiCursorModifier` alt (the default) makes Cmd the link modifier, Ctrl off macOS.
        if self.setting(MULTI_CURSOR_MODIFIER.key) == "ctrlCmd" { modifiers.alt } else { ctrl_cmd(OS, modifiers) }
    }

    /// `_getLinkHoverString`: "[Follow link](target) (cmd + click)", the click label after the modifier.
    fn terminal_link_hover_text(&self, hovered: &HoveredLink) -> String {
        let click = match (self.setting(MULTI_CURSOR_MODIFIER.key) == "ctrlCmd", OS == Os::Macintosh) {
            (true, true) => crate::nls::localize_key(Some("vs/workbench/contrib/terminalContrib/links/browser/terminalLinkManager#terminalLinkHandler.followLinkAlt.mac"), "option + click"),
            (true, false) => crate::nls::localize_key(Some("vs/workbench/contrib/terminalContrib/links/browser/terminalLinkManager#terminalLinkHandler.followLinkAlt"), "alt + click"),
            (false, true) => crate::nls::localize_key(Some("vs/workbench/contrib/terminalContrib/links/browser/terminalLinkManager#terminalLinkHandler.followLinkCmd"), "cmd + click"),
            (false, false) => crate::nls::localize_key(Some("vs/workbench/contrib/terminalContrib/links/browser/terminalLinkManager#terminalLinkHandler.followLinkCtrl"), "ctrl + click"),
        };
        // The hover's markdown only links schemes, so a path links through its file URI. Terminal output is
        // untrusted: characters that could end the link and start another are percent-encoded.
        let (target, label) = match &hovered.link {
            TerminalLink::Url(url) => (url.clone(), None),
            // `_getLinkHoverString(text, text)`: the label is the target, which the screen does not show.
            TerminalLink::Osc(uri) => (link_target(uri), Some(escape_markdown(uri))),
            TerminalLink::File { path, .. } => (crate::editor_history::file_uri_string(path), None),
            TerminalLink::Extension { text, label, .. } => {
                (link_target(text), label.as_deref().map(escape_markdown))
            }
        };
        let mut encoded = String::new();
        for character in target.chars() {
            match character {
                c if c.is_whitespace() || c.is_control() || "()[]<>\"'\\".contains(c) => {
                    let mut buffer = [0; 4];
                    for byte in c.encode_utf8(&mut buffer).bytes() {
                        encoded.push_str(&format!("%{byte:02X}"));
                    }
                }
                c => encoded.push(c),
            }
        }
        let label = label.unwrap_or_else(|| crate::nls::localize_key(Some("vs/workbench/contrib/terminalContrib/links/browser/terminalLinkManager#followLink"), "Follow link").into_owned());
        format!("[{label}]({encoded}) ({click})")
    }

    /// The cells of the hovered link to underline in pane `id`, while the modifier is down.
    pub(super) fn terminal_link_underline(&self, id: u32) -> Option<&[(i32, usize)]> {
        self.terminal_view.hovered_link.as_ref().filter(|link| link.id == id && self.terminal_view.link_modifier).map(|link| link.cells.as_slice())
    }

    fn open_terminal_file_link(&mut self, path: PathBuf, line: Option<u32>, column: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(path, true, window, cx);
        let Some(line) = line else { return };
        let viewport = self.editors.viewport;
        let Some(editor) = self.editors.active_mut() else { return };
        let position = validate(&editor.document().lines, line as usize, column.unwrap_or(1) as usize);
        editor.set_selections(vec![Selection::caret(position)]);
        editor.reveal_range(position, position, VerticalReveal::CenterIfOutsideViewport, viewport);
        self.cursor_position_changed(Cursor { moved: true, source: "code.jump", reveal: Reveal::Nothing }, cx);
        self.editor_scrolled(cx);
    }
}

/// `IBufferCellPosition`: 1-based column (`x`) and line (`y`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BufferCellPosition {
    x: usize,
    y: i32,
}

/// `IBufferRange`: inclusive 1-based start and end buffer cell positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BufferRange {
    start: BufferCellPosition,
    end: BufferCellPosition,
}

impl BufferRange {
    fn contains(&self, position: BufferCellPosition) -> bool {
        if position.y < self.start.y || position.y > self.end.y {
            return false;
        }
        if position.y == self.start.y && position.x < self.start.x {
            return false;
        }
        if position.y == self.end.y && position.x > self.end.x {
            return false;
        }
        true
    }
}

/// `IRange`: 1-based line and UTF-16 column range (`end_column` exclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinkRange {
    start_line_number: i32,
    start_column: usize,
    end_line_number: i32,
    end_column: usize,
}

/// `terminalLinkHelpers.ts` `TerminalLinkLine`: the text searched by one detector request and its mapping from UTF-16
/// offsets to visible buffer cells.
struct TerminalLinkLine {
    lines: Vec<ghostty_vt::Row>,
    cols: usize,
    start_line: i32,
    text: String,
    utf16_len: usize,
    row_ends: Vec<usize>,
    row: Option<usize>,
    x: usize,
    column: usize,
}

impl TerminalLinkLine {
    fn new(lines: Vec<ghostty_vt::Row>, cols: usize, start_line: i32) -> Self {
        let mut text = String::new();
        let mut utf16_len = 0;
        let mut row_ends = Vec::new();
        let max_rows = lines.len().min(2048.max(cols * 2) + 1);
        for (row, line) in lines.iter().take(max_rows).enumerate() {
            let start = text.len();
            append_visible_line_text(&mut text, line, cols);
            utf16_len += text[start..].encode_utf16().count();
            if row + 1 < max_rows {
                row_ends.push(utf16_len);
            }
        }
        Self { lines, cols, start_line, text, utf16_len, row_ends, row: None, x: 0, column: 1 }
    }

    fn from_terminal(term: &ghostty_vt::Term, row: i32) -> Self {
        let cols = term.columns();
        let top = -(term.history_size() as i32);
        let bottom = term.screen_lines() as i32 - 1;
        let mut first = row;
        while first > top && term.wraps(Line(first - 1)) {
            first -= 1;
        }
        let mut last = row;
        while last < bottom && term.wraps(Line(last)) {
            last += 1;
        }
        let lines = (first..=last).map(|line| term.row(Line(line))).collect();
        Self::new(lines, cols, first)
    }

    /// Whether the frame DEC 2026 holds shows this same wrapped line, in its rows on the screen.
    fn is_shown(&self, term: &ghostty_vt::Term) -> bool {
        let held = |line: i32| usize::try_from(line + term.display_offset() as i32).ok().and_then(|row| term.held_row(row));
        let starts_here = held(self.start_line - 1).is_none_or(|row| !row[Column(self.cols - 1)].flags.contains(Flags::WRAPLINE));
        starts_here && (self.start_line..).zip(&self.lines).all(|(line, row)| held(line).is_none_or(|shown| shown == row))
    }

    fn get_buffer_range(&mut self, range: LinkRange) -> BufferRange {
        BufferRange {
            start: self.get_position(range.start_column, range.start_line_number, false),
            end: self.get_position(range.end_column.saturating_sub(1), range.end_line_number, true),
        }
    }

    fn get_position(&mut self, column: usize, line_number: i32, is_end: bool) -> BufferCellPosition {
        let row = self.row_ends.partition_point(|&end| end < column);
        // Ordered links can resume at the previous cell; overlaps and out-of-order links can rewind.
        if self.row != Some(row) || column < self.column {
            self.row = Some(row);
            self.x = 0;
            self.column = if row > 0 { self.row_ends[row - 1] } else { 0 } + 1;
        }
        let y = self.start_line + line_number + row as i32;
        if let Some(line) = self.lines.get(row) {
            let limit = self.cols.min(line.len());
            while column >= self.column && self.x < limit {
                let cell = &line[Column(self.x)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    self.x += 1;
                    continue;
                }
                let length = cell.c.len_utf16() + cell.zerowidth.iter().map(|ch| ch.len_utf16()).sum::<usize>();
                let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                if column < self.column + length {
                    let x = if is_end { (self.x + width).min(self.cols) } else { self.x + 1 };
                    return BufferCellPosition { x, y };
                }
                self.column += length;
                self.x += width;
            }
        }

        // Preserve the unadjusted remainder if the buffer no longer contains the requested cells.
        let offset = self.x + column.saturating_sub(self.column);
        let cols = self.cols.max(1);
        BufferCellPosition { x: offset % cols + 1, y: y + (offset / cols) as i32 }
    }

    /// The screen cells covered by `range`, including wide-character tail cells and skipping leading wrap spacers.
    fn cells_in_range(&self, range: BufferRange) -> Vec<(i32, usize)> {
        let mut cells = Vec::new();
        for y in range.start.y..=range.end.y {
            let grid_line = y - 1;
            let row_index = usize::try_from(grid_line - self.start_line).ok();
            let col_start = if y == range.start.y { range.start.x.saturating_sub(1) } else { 0 };
            let col_end = if y == range.end.y { range.end.x } else { self.cols }.min(self.cols);
            for col in col_start..col_end {
                if row_index.and_then(|index| self.lines.get(index)).is_some_and(|line| col < line.len() && line[Column(col)].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)) {
                    continue;
                }
                cells.push((grid_line, col));
            }
        }
        cells
    }
}

/// `terminalLinkHelpers.ts` `getVisibleLineText`: the line's visible cells up to `cols`, skipping wide-character
/// spacers and trimming blank cells past the text on unwrapped rows.
fn append_visible_line_text(text: &mut String, line: &ghostty_vt::Row, cols: usize) {
    let limit = line.len().min(cols);
    let wraps = limit > 0 && line[Column(limit - 1)].flags.contains(Flags::WRAPLINE);
    let start = text.len();
    for column in 0..limit {
        let cell = &line[Column(column)];
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        text.push(cell.c);
        for &combining in &cell.zerowidth {
            text.push(combining);
        }
    }
    if !wraps {
        let trimmed = start + text[start..].trim_end_matches(' ').len();
        text.truncate(trimmed);
    }
}

/// Converts a 0-based char range in `text` to a 1-based UTF-16 `LinkRange`.
fn char_range_to_utf16(text: &str, range: std::ops::Range<usize>) -> LinkRange {
    let mut utf16 = 0;
    let mut start_utf16 = None;
    let mut end_utf16 = None;
    for (index, ch) in text.chars().enumerate() {
        if index == range.start {
            start_utf16 = Some(utf16);
        }
        if index == range.end {
            end_utf16 = Some(utf16);
            break;
        }
        utf16 += ch.len_utf16();
    }
    let start = start_utf16.unwrap_or(utf16);
    let end = end_utf16.unwrap_or(utf16);
    LinkRange { start_line_number: 1, start_column: start + 1, end_line_number: 1, end_column: end + 1 }
}

/// Extracts the substring of `text` for a 0-based UTF-16 code-unit range.
fn utf16_slice(text: &str, start: usize, length: usize) -> String {
    let end = start + length;
    let mut offset = 0;
    let mut result = String::new();
    for ch in text.chars() {
        let next = offset + ch.len_utf16();
        if next > start && offset < end {
            result.push(ch);
        }
        offset = next;
        if offset >= end {
            break;
        }
    }
    result
}

/// One `ITerminalLinkDto` of the `$provideLinks` answer.
fn provided_link(dto: &Value) -> Option<ProvidedLink> {
    Some(ProvidedLink { id: dto["id"].as_u64()?, start: dto["startIndex"].as_u64()? as usize, length: dto["length"].as_u64()? as usize, label: dto["label"].as_str().map(str::to_owned) })
}

/// The first provided link covering `pointer`, and its buffer range.
fn provided_link_at(instance: u32, link_line: &mut TerminalLinkLine, links: &[ProvidedLink], pointer: BufferCellPosition) -> Option<(TerminalLink, BufferRange)> {
    for link in links {
        if link.length == 0 || link.length > link_line.utf16_len.saturating_sub(link.start) {
            continue;
        }
        let buffer_range = link_line.get_buffer_range(LinkRange {
            start_line_number: 1,
            start_column: link.start + 1,
            end_line_number: 1,
            end_column: link.start + link.length + 1,
        });
        if buffer_range.contains(pointer) {
            let text = utf16_slice(&link_line.text, link.start, link.length);
            return Some((TerminalLink::Extension { instance, id: link.id, text, label: link.label.clone() }, buffer_range));
        }
    }
    None
}

/// `_getLinkHoverString`: a target with a space in it is replaced whole.
fn link_target(text: &str) -> String {
    if text.chars().any(char::is_whitespace) { crate::nls::localize_key(Some("vs/workbench/contrib/terminalContrib/links/browser/terminalLinkManager#followLinkUrl"), "Link").into_owned() } else { text.to_owned() }
}

/// `MarkdownString.appendText`: the label shows as plain text. `<` and `&` are escaped too: a tag or an entity in it
/// would hide a part of the link's target.
fn escape_markdown(text: &str) -> String {
    let mut escaped = String::new();
    for character in text.chars() {
        if character.is_whitespace() {
            escaped.push_str("&nbsp;");
            continue;
        }
        if "\\`*_{}[]()#+-!~<>&".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// xterm.js OscLinkProvider.ts `provideLinks`: the OSC 8 link on the cell at `line` and `column`, and the cells around
/// it with the same target, over the rows the line wraps on.
// Ghostty's API has no link id, so two links with one target and no cell between them are one link here.
fn osc_link_at(term: &ghostty_vt::Term, line: i32, column: usize) -> Option<(String, Vec<(i32, usize)>)> {
    let columns = term.columns();
    if column >= columns {
        return None;
    }
    let uri = term.hyperlink(Point::new(Line(line), Column(column)))?;
    let (top, bottom) = (-(term.history_size() as i32), term.screen_lines() as i32 - 1);
    // The blank a wide character leaves at the end of a row when it wraps is no part of the link.
    let is_wrap_spacer = |line: i32, column: usize| term.cell(Point::new(Line(line), Column(column))).flags.contains(Flags::LEADING_WIDE_CHAR_SPACER);
    let before = |(line, column): (i32, usize)| match column {
        0 if line > top && term.wraps(Line(line - 1)) => {
            let last = columns - 1;
            Some((line - 1, if last > 0 && is_wrap_spacer(line - 1, last) { last - 1 } else { last }))
        }
        0 => None,
        _ => Some((line, column - 1)),
    };
    let after = |(line, column): (i32, usize)| match column + 1 {
        next if next < columns && !is_wrap_spacer(line, next) => Some((line, next)),
        _ if line < bottom && term.wraps(Line(line)) => Some((line + 1, 0)),
        _ => None,
    };
    let in_link = |&(line, column): &(i32, usize)| term.hyperlink(Point::new(Line(line), Column(column))).as_ref() == Some(&uri);
    let mut cells: Vec<_> = std::iter::successors(before((line, column)).filter(in_link), |&cell| before(cell).filter(in_link)).take(MAX_OSC_LINK_CELLS).collect();
    cells.reverse();
    cells.extend(std::iter::successors(Some((line, column)), |&cell| after(cell).filter(in_link)).take(MAX_OSC_LINK_CELLS));
    Some((uri, cells))
}

/// The link covering `pointer` and its buffer range: a URL first (the URI detector runs before the local one), then
/// an existing file path resolved against the terminal's cwd and `~`.
fn link_at(link_line: &mut TerminalLinkLine, pointer: BufferCellPosition, cwd: &Path, home: Option<&Path>) -> Option<(TerminalLink, BufferRange)> {
    for link in compute_links(&[link_line.text.as_str()]) {
        let range = link.start_column - 1..link.end_column - 1;
        let buffer_range = link_line.get_buffer_range(char_range_to_utf16(&link_line.text, range));
        if buffer_range.contains(pointer) {
            return Some((TerminalLink::Url(link.url), buffer_range));
        }
    }
    for parsed in detect_links(&link_line.text) {
        let start = parsed.prefix.as_ref().map_or(parsed.path.index, |prefix| prefix.index);
        let end = parsed.suffix.as_ref().map_or(parsed.path.index + parsed.path.text.chars().count(), |suffix| suffix.suffix.index + suffix.suffix.text.chars().count());
        let buffer_range = link_line.get_buffer_range(char_range_to_utf16(&link_line.text, start..end));
        if !buffer_range.contains(pointer) {
            continue;
        }
        let raw = parsed.path.text.as_str();
        let path = match (raw.strip_prefix("~/"), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => cwd.join(raw),
        };
        if !files::unc::is_unc_access_allowed(&path) || !path.is_file() {
            return None;
        }
        let (line, column) = parsed.suffix.map_or((None, None), |suffix| (suffix.row, suffix.col));
        return Some((TerminalLink::File { path, line, column }, buffer_range));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_colors() -> crate::terminal::colors::TerminalColors {
        let app_root = std::path::Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        crate::terminal::colors::TerminalColors::new(&crate::theme::load_theme(&[themes], "Dark Modern").unwrap())
    }

    fn link_line_for(text: &str, cols: u16) -> TerminalLinkLine {
        let mut term = ghostty_vt::Term::new(cols, 10, ghostty_vt::Config::default());
        term.advance(text.as_bytes());
        let last = term.cursor().point.line.0;
        let lines = (0..=last).map(|row| term.row(Line(row))).collect();
        TerminalLinkLine::new(lines, cols as usize, 0)
    }

    fn range(start_column: usize, end_column: usize) -> LinkRange {
        LinkRange { start_line_number: 1, start_column, end_line_number: 1, end_column }
    }

    fn buf_range(start: (usize, i32), end: (usize, i32)) -> BufferRange {
        BufferRange { start: BufferCellPosition { x: start.0, y: start.1 }, end: BufferCellPosition { x: end.0, y: end.1 } }
    }

    #[test]
    fn urls_and_existing_files_with_suffixes() {
        let dir = std::env::temp_dir().join(format!("terminal-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        let text = "see https://example.com/a and src/main.rs:12:5 or missing.rs:3";
        let mut line = link_line_for(text, 80);
        assert_eq!(link_at(&mut line, BufferCellPosition { x: 7, y: 1 }, &dir, None), Some((TerminalLink::Url("https://example.com/a".into()), buf_range((5, 1), (25, 1)))));
        assert_eq!(link_at(&mut line, BufferCellPosition { x: 33, y: 1 }, &dir, None), Some((TerminalLink::File { path: dir.join("src/main.rs"), line: Some(12), column: Some(5) }, buf_range((31, 1), (46, 1)))));
        assert_eq!(link_at(&mut line, BufferCellPosition { x: 53, y: 1 }, &dir, None), None);
        assert_eq!(link_at(&mut line, BufferCellPosition { x: 1, y: 1 }, &dir, None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `//var/...` is `/var/...` on macOS and Linux, and a path on UNC host `var` to the check.
    #[cfg(unix)]
    #[test]
    fn a_file_on_a_refused_unc_host_is_not_probed() {
        let dir = std::env::temp_dir().join(format!("terminal-links-unc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.rs"), "fn main() {}\n").unwrap();
        let text = format!("/{}", dir.join("main.rs").display());
        let host = dir.components().nth(1).unwrap().as_os_str().to_str().unwrap().to_owned();
        let mut line = link_line_for(&text, 200);
        files::unc::restrict_unc_access_on_this_thread(Some(&[]));
        assert_eq!(link_at(&mut line, BufferCellPosition { x: 4, y: 1 }, Path::new("/"), None), None);
        files::unc::restrict_unc_access_on_this_thread(Some(&[&host]));
        assert!(link_at(&mut line, BufferCellPosition { x: 4, y: 1 }, Path::new("/"), None).is_some());
        files::unc::restrict_unc_access_on_this_thread(None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_link_wrapped_over_two_rows_is_found_from_either_row() {
        let colors = test_colors();
        let launch = crate::terminal::ShellLaunchConfig { extension_pty: true, cwd: std::env::temp_dir(), ..Default::default() };
        let (mut instance, _) = crate::terminal::TerminalInstance::new(1, launch, 20, 4, ghostty_vt::Config::default());
        instance.process(b"go https://example.com/abc/def ok", &colors);
        let mut line = TerminalLinkLine::from_terminal(&instance.term, 1);
        assert_eq!(line.text, "go https://example.com/abc/def ok");
        let (link, buffer_range) = link_at(&mut line, BufferCellPosition { x: 3, y: 2 }, Path::new("/"), None).unwrap();
        assert_eq!(link, TerminalLink::Url("https://example.com/abc/def".into()));
        assert_eq!(buffer_range, buf_range((4, 1), (10, 2)));
        let cells = line.cells_in_range(buffer_range);
        assert_eq!((cells[0], *cells.last().unwrap()), ((0, 3), (1, 9)));
    }

    /// terminalLinkHelpers.test.ts: wrapped Unicode 11 emoji includes both cells.
    #[test]
    fn wrapped_unicode_11_emoji_includes_both_cells() {
        let mut line = link_line_for("abcd🙂x", 5);
        assert_eq!(line.text, "abcd🙂x");
        assert_eq!(line.get_buffer_range(range(5, 7)), buf_range((1, 2), (2, 2)));
    }

    /// terminalLinkHelpers.test.ts: wide character clipped at the right edge in the alternate buffer clamps to `cols`.
    #[test]
    fn clipped_wide_character_in_alternate_buffer_stops_at_visible_edge() {
        let mut term = ghostty_vt::Term::new(7, 4, ghostty_vt::Config::default());
        term.advance("\x1b[?1049habcd文Z".as_bytes());
        term.resize(5, 4);
        let mut line = TerminalLinkLine::new(vec![term.row(Line(0))], term.columns(), 0);
        // If the backend cleared the clipped wide cell on resize, also check an explicitly truncated row with a
        // wide cell at column 4 of 5.
        if line.text == "abcd文" {
            assert_eq!(line.get_buffer_range(range(5, 6)), buf_range((5, 1), (5, 1)));
        } else {
            let mut full = ghostty_vt::Term::new(7, 4, ghostty_vt::Config::default());
            full.advance("\x1b[?1049habcd文Z".as_bytes());
            let mut clipped = TerminalLinkLine::new(vec![full.row(Line(0))], 5, 0);
            assert_eq!(clipped.text, "abcd文");
            assert_eq!(clipped.get_buffer_range(range(5, 6)), buf_range((5, 1), (5, 1)));
        }
    }

    #[test]
    fn extension_ranges_must_fit_the_visible_utf16_text() {
        let mut line = link_line_for("abc", 10);
        let pointer = BufferCellPosition { x: 1, y: 1 };
        for (start, length) in [(0, 4), (0, usize::MAX), (usize::MAX, 1)] {
            let links = [ProvidedLink { id: 1, start, length, label: None }];
            assert!(provided_link_at(1, &mut line, &links, pointer).is_none());
        }
    }

    /// terminalLinkHelpers.test.ts: overlapping and out-of-order ranges reuse the wrapped row boundaries.
    #[test]
    fn overlapping_and_out_of_order_wrapped_ranges() {
        let mut line = link_line_for("abcd文xyz", 5);
        let ranges: Vec<BufferRange> = [(7, 9), (6, 8), (4, 6)].into_iter().map(|(s, e)| line.get_buffer_range(range(s, e))).collect();
        assert_eq!(ranges, vec![buf_range((4, 2), (5, 2)), buf_range((3, 2), (4, 2)), buf_range((4, 1), (2, 2))]);
    }

    /// terminalLinkHelpers.test.ts: ASCII, wide, combining and multi-row ranges.
    #[test]
    fn terminal_link_helpers_cases() {
        // ascii
        let mut line = link_line_for("AA http://t.com/f/", 11);
        assert_eq!(line.get_buffer_range(range(4, 19)), buf_range((4, 1), (7, 2)));

        // wide before link
        let mut line = link_line_for("A文 http://t.com/f/", 11);
        assert_eq!(line.get_buffer_range(range(4, 19)), buf_range((5, 1), (8, 2)));

        // multi-character emoji (ghostty_vt uses Unicode 11 width 2 for 🙂, matching VS Code's Unicode11Addon)
        let mut line = link_line_for("A🙂 http://", 11);
        assert_eq!(line.get_buffer_range(range(1, 4)), buf_range((1, 1), (3, 1)));

        // combining characters before link
        let mut line = link_line_for("Ae\u{0301} http://t.com/f/", 11);
        assert_eq!(line.get_buffer_range(range(5, 20)), buf_range((4, 1), (7, 2)));

        // wide inside link
        let mut line = link_line_for("AA http://t.com/文/", 11);
        assert_eq!(line.get_buffer_range(range(4, 19)), buf_range((4, 1), (8, 2)));

        // wide before and inside link
        let mut line = link_line_for("A文 http://t.com/文/", 11);
        assert_eq!(line.get_buffer_range(range(4, 19)), buf_range((5, 1), (9, 2)));

        // emoji before and wide inside link (🙂 has width 2 in Unicode 11)
        let mut line = link_line_for("A🙂 http://t.com/文/", 11);
        assert_eq!(line.get_buffer_range(range(5, 20)), buf_range((5, 1), (9, 2)));

        // ascii, link starts on wrapped row
        let mut line = link_line_for("AAAAAAAAAAAAA http://t.com/f/", 11);
        assert_eq!(line.get_buffer_range(range(15, 30)), buf_range((4, 2), (7, 3)));

        // wide before link, link starts on wrapped row
        let mut line = link_line_for("AAAAAAAAAAAA文 http://t.com/f/", 11);
        assert_eq!(line.get_buffer_range(range(15, 30)), buf_range((5, 2), (8, 3)));

        // regression #147619
        let mut line = link_line_for("获取模板 25235168 的预览图失败", 30);
        assert_eq!(line.get_buffer_range(range(1, 5)), buf_range((1, 1), (8, 1)));
        assert_eq!(line.get_buffer_range(range(6, 14)), buf_range((10, 1), (17, 1)));
        assert_eq!(line.get_buffer_range(range(15, 21)), buf_range((19, 1), (30, 1)));

        // wide inside link, starts on wrapped row
        let mut line = link_line_for("AAAAAAAAAAAAA http://t.com/文/", 11);
        assert_eq!(line.get_buffer_range(range(15, 30)), buf_range((4, 2), (8, 3)));

        // wide before and inside link #2
        let mut line = link_line_for("AAAAAAAAAAAA文 http://t.com/文/", 11);
        assert_eq!(line.get_buffer_range(range(15, 30)), buf_range((5, 2), (9, 3)));

        // several wide before link
        let mut line = link_line_for("A文文AAAAAAAA文文 http://t.com/f/", 11);
        assert_eq!(line.get_buffer_range(range(15, 30)), buf_range((8, 2), (11, 3)));

        // several wide before and inside link
        let mut line = link_line_for("A文文AAAAAAAA文文 http://t.com/文文/", 11);
        assert_eq!(line.get_buffer_range(range(15, 31)), buf_range((8, 2), (3, 4)));
    }

    /// terminalLocalLinkDetector.test.ts: wrapped wide characters in a file path stay clickable through the last char.
    #[test]
    fn wrapped_wide_character_file_path_is_clickable_through_last_character() {
        let dir = std::env::temp_dir().join(format!("terminal-links-wide-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("文文文文")).unwrap();
        let file = dir.join("文文文文").join("𬹼文文文.txt");
        std::fs::write(&file, "ok\n").unwrap();
        let rel = "./文文文文/𬹼文文文.txt";
        let mut line = link_line_for(&format!("目录目录目录 {rel} (more)"), 8);
        assert_eq!(line.text, format!("目录目录目录 {rel} (more)"));
        // Leading wrap spacers on rows 1 and 3 must not split the path; clicking the final 't' at (6, 5) finds the file.
        let (link, buffer_range) = link_at(&mut line, BufferCellPosition { x: 6, y: 5 }, &dir, None).unwrap();
        assert_eq!(link, TerminalLink::File { path: dir.join(rel), line: None, column: None });
        assert_eq!(buffer_range, buf_range((6, 2), (6, 5)));
        // A wide character at the end of a link is clickable on its second cell and underlines both cells.
        let file_wide = dir.join("文文文文").join("文");
        std::fs::write(&file_wide, "ok\n").unwrap();
        let mut wide_end = link_line_for("目录 ./文文文文/文 end", 80);
        let (link, wide_range) = link_at(&mut wide_end, BufferCellPosition { x: 18, y: 1 }, &dir, None).unwrap();
        assert_eq!(link, TerminalLink::File { path: dir.join("./文文文文/文"), line: None, column: None });
        assert_eq!(wide_range, buf_range((6, 1), (18, 1)));
        assert_eq!(*wide_end.cells_in_range(wide_range).last().unwrap(), (0, 17));

        // Also match upstream's exact absolute path coordinates: `目录目录目录 /文文文文/𬹼文文文.txt (more)` -> [[6, 2], [4, 5]].
        let mut abs_line = link_line_for("目录目录目录 /文文文文/𬹼文文文.txt (more)", 8);
        let parsed = detect_links(&abs_line.text);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].path.text, "/文文文文/𬹼文文文.txt");
        let start = parsed[0].path.index;
        let end = start + parsed[0].path.text.chars().count();
        assert_eq!(abs_line.get_buffer_range(char_range_to_utf16(&abs_line.text, start..end)), buf_range((6, 2), (4, 5)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// terminalUriLinkDetector.test.ts: URLs preceded by wide characters have exact end columns.
    #[test]
    fn urls_after_wide_characters_have_exact_ranges() {
        let mut line = link_line_for("請參閱 http://go.microsoft.com/fwlink/?LinkId=761051。", 80);
        let (link, buffer_range) = link_at(&mut line, BufferCellPosition { x: 8, y: 1 }, Path::new("/"), None).unwrap();
        assert_eq!(link, TerminalLink::Url("http://go.microsoft.com/fwlink/?LinkId=761051".into()));
        assert_eq!(buffer_range, buf_range((8, 1), (52, 1)));

        let mut line = link_line_for("（請參閱 http://go.microsoft.com/fwlink/?LinkId=761051）", 80);
        let (link, buffer_range) = link_at(&mut line, BufferCellPosition { x: 10, y: 1 }, Path::new("/"), None).unwrap();
        assert_eq!(link, TerminalLink::Url("http://go.microsoft.com/fwlink/?LinkId=761051".into()));
        assert_eq!(buffer_range, buf_range((10, 1), (54, 1)));
    }

    fn osc(uri: &str, text: &str) -> String {
        format!("\x1b]8;;{uri}\x07{text}\x1b]8;;\x07")
    }

    /// xterm.js OscLinkProvider.test.ts, the terminal 5 columns wide.
    #[test]
    fn osc_link_provider_cases() {
        let (first, second) = ("https://example.com/1", "https://example.com/2");
        let ends = |output: String, line, column| {
            let mut term = ghostty_vt::Term::new(5, 5, ghostty_vt::Config::default());
            term.advance(output.as_bytes());
            let (uri, cells) = osc_link_at(&term, line, column).expect("a link");
            (uri, cells[0], *cells.last().unwrap())
        };
        // expands a wrapped link range backward to the previous line
        assert_eq!(ends(format!("aa{}x", osc(first, "bbbcccc")), 1, 0), (first.into(), (0, 2), (1, 3)));
        // expands a wrapped link range forward when a link ends at line boundary
        assert_eq!(ends(format!("{}ccc", osc(first, "aaaaabb")), 0, 0), (first.into(), (0, 0), (1, 1)));
        // does not merge wrapped links with different url ids
        assert_eq!(ends(format!("{}{}cc", osc(first, "aaaaa"), osc(second, "bbb")), 0, 0), (first.into(), (0, 0), (0, 4)));
    }

    /// A link stops at another link, has both cells of a wide character and is found from each of its cells.
    #[test]
    fn an_osc_8_link_covers_its_cells_over_wrapped_rows() {
        let (first, second) = ("https://example.com/1", "https://example.com/2");
        let mut term = ghostty_vt::Term::new(5, 4, ghostty_vt::Config::default());
        // Rows: "a!6bc", "de 界", "x".
        term.advance(format!("a{}{} {}x", osc(first, "!6"), osc(second, "bcde"), osc(first, "界")).as_bytes());
        let link = |line, column| osc_link_at(&term, line, column);
        assert_eq!(link(0, 0), None);
        for column in [1, 2] {
            assert_eq!(link(0, column), Some((first.into(), vec![(0, 1), (0, 2)])));
        }
        for (line, column) in [(0, 3), (0, 4), (1, 0), (1, 1)] {
            assert_eq!(link(line, column), Some((second.into(), vec![(0, 3), (0, 4), (1, 0), (1, 1)])));
        }
        assert_eq!(link(1, 2), None);
        for column in [3, 4] {
            assert_eq!(link(1, column), Some((first.into(), vec![(1, 3), (1, 4)])));
        }
        assert_eq!((link(2, 0), link(0, 5)), (None, None));
    }

    #[test]
    fn the_hover_label_shows_every_character_of_the_target() {
        for uri in ["https://good.example<a b=\"@evil.example/\">", "https://good.example<?x?>@evil.example", "https://good.example&sol;@evil.example", "https://good.example/a_b*c*~d~`e`"] {
            let hover = json!({ "value": format!("[{}](https://example.com)", escape_markdown(uri)), "isTrusted": true });
            let shown = crate::markdown::plain_text(&crate::markdown::parse(&crate::markdown::MarkdownString::from_value(&hover)));
            assert_eq!(shown.replace('\u{a0}', " "), uri);
        }
    }

    #[test]
    fn a_link_over_the_whole_scrollback_is_cut() {
        let mut term = ghostty_vt::Term::new(80, 24, ghostty_vt::Config::default());
        term.advance(osc("https://example.com", &"a".repeat(80 * 500)).as_bytes());
        let (_, cells) = osc_link_at(&term, -100, 0).unwrap();
        assert_eq!(cells.len(), 2 * MAX_OSC_LINK_CELLS);
    }

    /// A wide character that does not fit leaves a blank at the end of the row: the link goes on past it.
    #[test]
    fn an_osc_8_link_skips_the_blank_before_a_wrapped_wide_character() {
        let mut term = ghostty_vt::Term::new(5, 4, ghostty_vt::Config::default());
        term.advance(osc("https://example.com", "abcd界").as_bytes());
        let cells = vec![(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (1, 1)];
        for (line, column) in [(0, 0), (1, 1)] {
            assert_eq!(osc_link_at(&term, line, column), Some(("https://example.com".into(), cells.clone())));
        }
    }

    /// A workbench with settings in `dir` and a terminal that shows `output`.
    fn workbench_with_output<'a>(dir: &Path, output: &str, cx: &'a mut gpui::TestAppContext) -> (gpui::Entity<Workbench>, u32, &'a mut gpui::VisualTestContext) {
        let app_root = std::path::Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        std::fs::create_dir_all(dir.join("User")).unwrap();
        let settings = std::sync::Arc::new(std::sync::Mutex::new(config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None)));
        let host = crate::host_sync::HostSync::new(std::sync::mpsc::channel().0);
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), settings, host, cx));
        let id = workbench.update_in(cx, |workbench, window, cx| {
            let launch = crate::terminal::ShellLaunchConfig { extension_pty: true, cwd: dir.to_path_buf(), ..Default::default() };
            let id = workbench.add_terminal(launch, None, window, cx);
            workbench.terminal_data(id, output.as_bytes(), window, cx);
            id
        });
        cx.run_until_parked();
        (workbench, id, cx)
    }

    fn click(workbench: &gpui::Entity<Workbench>, id: u32, column: usize, cx: &mut gpui::VisualTestContext) -> bool {
        let opened = workbench.update_in(cx, |workbench, window, cx| workbench.open_terminal_link(id, 0, column, window, cx));
        cx.run_until_parked();
        opened
    }

    /// The target wins over a URL in the text, the hover names it, and the trusted domains prompt comes before the browser.
    #[gpui::test]
    fn an_osc_8_link_opens_its_target_and_not_its_text(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-osc-{}", std::process::id()));
        let target = "https://example.com/group/project/-/merge_requests/6";
        let (workbench, id, cx) = workbench_with_output(&dir, &format!("{} {}", osc(target, "!6"), osc(target, "https://example.org/")), cx);
        for column in [0, 5] {
            let hovered = workbench.read_with(cx, |workbench, _| workbench.terminal_link_at(id, 0, column)).expect("a link");
            assert_eq!(hovered.link, TerminalLink::Osc(target.into()));
            let text = workbench.read_with(cx, |workbench, _| workbench.terminal_link_hover_text(&hovered));
            assert!(text.starts_with(&format!("[{}]({target}) (", escape_markdown(target))), "{text}");
        }
        assert!(click(&workbench, id, 0, cx));
        assert_eq!(cx.opened_url(), None, "example.com is no trusted domain");
        workbench.read_with(cx, |workbench, _| workbench.application_storage.lock().unwrap().set(crate::trusted_domains::STORAGE_KEY, json!(["https://example.com"]).to_string()));
        assert!(click(&workbench, id, 0, cx));
        assert_eq!(cx.opened_url().as_deref(), Some(target));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// terminalLinkManager.ts `linkHandler.activate`: another scheme asks, and "Allow" is kept in the setting.
    #[gpui::test]
    fn an_osc_8_link_with_another_scheme_asks_first(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-scheme-{}", std::process::id()));
        let (workbench, id, cx) = workbench_with_output(&dir, &osc("ssh://example.com", "docs"), cx);
        let prompt = |cx: &mut gpui::VisualTestContext| {
            workbench.read_with(cx, |workbench, _| {
                let item = workbench.notifications.model.items.first().expect("a prompt");
                assert_eq!(item.message.raw, "Opening URIs can be insecure, do you want to allow opening links with the scheme ssh?");
                assert_eq!(item.primary.iter().map(|action| action.label.as_str()).collect::<Vec<_>>(), ["Allow ssh"]);
                item.key
            })
        };
        assert!(click(&workbench, id, 0, cx));
        let key = prompt(cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.close_notification(key, window, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_url(), None, "a closed prompt opens nothing");

        assert!(click(&workbench, id, 0, cx));
        let key = prompt(cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.run_notification_action(key, 0, window, cx));
        cx.run_until_parked();
        assert_eq!(cx.opened_url().as_deref(), Some("ssh://example.com"));
        let allowed = workbench.read_with(cx, |workbench, _| workbench.setting(ALLOWED_LINK_SCHEMES));
        assert_eq!(allowed, json!(["file", "http", "https", "mailto", "vscode", "vscode-insiders", "ssh"]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The hover of one target does not stay over the cells of another.
    #[gpui::test]
    fn output_over_a_hovered_osc_8_link_drops_its_hover(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-stale-{}", std::process::id()));
        let (workbench, id, cx) = workbench_with_output(&dir, &osc("https://example.com/a", "docs"), cx);
        let hovered = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.terminal_view.hovered_link.clone().map(|hovered| hovered.link));
        let output = |text: &str, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| workbench.terminal_data(id, text.as_bytes(), window, cx));
        workbench.update_in(cx, |workbench, window, cx| workbench.terminal_link_hover(id, 0, 1, Modifiers::default(), window, cx));
        output("\r\nmore", cx);
        assert_eq!(hovered(cx), Some(TerminalLink::Osc("https://example.com/a".into())));
        output(&format!("\x1b[H{}", osc("https://example.com/b", "docs")), cx);
        assert_eq!(hovered(cx), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The hover anchors on the painted pane.
    fn paint_pane(workbench: &mut Workbench, id: u32) {
        workbench.terminal_view.pane_bounds.insert(id, Bounds::new(point(px(0.), px(0.)), size(px(400.), px(200.))));
        let (bold_weight, normal_weight) = (gpui::FontWeight::BOLD, gpui::FontWeight::NORMAL);
        workbench.terminal_view.metrics = Some(grid::CellMetrics { family: "Menlo".into(), fallbacks: None, font_size: 12., bold_weight, normal_weight, line_height: 1., letter_spacing: 0., cell_width: 7., dom_cell_width: 7.2, cell_height: 16., descent: 3.3, scale: 2. });
    }

    /// The hovered link's cells, and whether a hover shows.
    fn hovered_cells(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext) -> (Option<Vec<(i32, usize)>>, bool) {
        workbench.read_with(cx, |workbench, _| (workbench.terminal_view.hovered_link.clone().map(|hovered| hovered.cells), workbench.hovers.is_shown()))
    }

    /// terminalLinkManager.ts `clearActiveLinkHover` disposes the hover: neither Alt nor the delay of a pointer that left keeps it.
    #[gpui::test]
    fn a_stale_osc_8_hover_goes_at_once_even_when_alt_locks_it(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-locked-{}", std::process::id()));
        let (workbench, id, cx) = workbench_with_output(&dir, &osc("https://example.com/a", "docs"), cx);
        workbench.update_in(cx, |workbench, window, cx| {
            paint_pane(workbench, id);
            workbench.terminal_link_hover(id, 0, 1, Modifiers::default(), window, cx);
            workbench.hover_modifiers_changed(true, cx);
        });
        assert!(hovered_cells(&workbench, cx).1);
        workbench.update_in(cx, |workbench, window, cx| workbench.terminal_data(id, format!("\x1b[H{}", osc("https://example.com/b", "docs")).as_bytes(), window, cx));
        assert_eq!(hovered_cells(&workbench, cx), (None, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The hover points at the link's cells: it goes when they change or move under one target, and stays when output
    /// only gives them another line number.
    #[gpui::test]
    fn an_osc_8_hover_follows_the_cells_of_its_link(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-cells-{}", std::process::id()));
        let target = "https://example.com/a";
        let (workbench, id, cx) = workbench_with_output(&dir, &osc(target, "docs"), cx);
        let hover = |row: i32, cx: &mut gpui::VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| {
                paint_pane(workbench, id);
                workbench.terminal_link_hover(id, row, 1, Modifiers::default(), window, cx);
            });
            assert!(hovered_cells(&workbench, cx).1);
        };
        let output = |text: &str, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| workbench.terminal_data(id, text.as_bytes(), window, cx));
        hover(0, cx);
        output(&format!("\x1b[H{}", osc(target, "longer docs")), cx);
        assert_eq!(hovered_cells(&workbench, cx), (None, false), "a longer link");

        let (rows, columns) = workbench.read_with(cx, |workbench, _| {
            let term = &workbench.terminal_view.instance(id).unwrap().term;
            (term.screen_lines(), term.columns())
        });
        output(&format!("\x1b[2J\x1b[H{}\r\n{}", osc(target, "docs"), "x\r\n".repeat(rows)), cx);
        let top = workbench.update_in(cx, |workbench, _, _| {
            let term = &mut workbench.terminal_view.instance_mut(id).unwrap().term;
            term.scroll_display(ghostty_vt::Scroll::Delta(2));
            (0..rows as i32).find(|row| term.hyperlink(Point::new(Line(row - term.display_offset() as i32), Column(1))).is_some()).expect("the link on the screen")
        });
        hover(top, cx);
        let before = hovered_cells(&workbench, cx);
        output("more\r\n", cx);
        let after = hovered_cells(&workbench, cx);
        assert!(before.1 && after.1, "the link did not move on the screen");
        assert_eq!(after.0.unwrap()[0].0, before.0.unwrap()[0].0 - 1, "the underline follows the line");

        output(&format!("\x1b[2J\x1b[H{}", osc(target, &"a".repeat(columns * 3))), cx);
        workbench.update_in(cx, |workbench, _, _| workbench.terminal_view.instance_mut(id).unwrap().term.scroll_display(ghostty_vt::Scroll::Bottom));
        hover(1, cx);
        workbench.update_in(cx, |workbench, _, cx| {
            workbench.terminal_view.instance_mut(id).unwrap().term.scroll_display(ghostty_vt::Scroll::Delta(1));
            workbench.drop_stale_osc_link(id, cx);
        });
        assert_eq!(hovered_cells(&workbench, cx), (None, false), "the link moved down a row");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// terminalLinkOpeners.ts `_openFileSchemeLink` awaits `stat`: a stalled mount does not hold the window.
    #[gpui::test]
    fn an_osc_8_file_link_reads_the_disk_off_the_main_thread(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-stat-{}", std::process::id()));
        let (workbench, id, cx) = workbench_with_output(&dir, &osc("file:///missing/file.txt", "a"), cx);
        let warnings = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.len());
        assert!(workbench.update_in(cx, |workbench, window, cx| workbench.open_terminal_link(id, 0, 0, window, cx)));
        assert_eq!(warnings(cx), 0, "the click does not wait for the disk");
        cx.run_until_parked();
        assert_eq!(warnings(cx), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The last click wins: a file the disk is slow to answer for does not open over the link clicked after it.
    #[gpui::test]
    fn a_later_click_cancels_an_osc_8_file_link_that_waits_for_the_disk(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-later-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let uri = |name: &str| {
            std::fs::write(dir.join(name), "text\n").unwrap();
            Uri::file(dir.join(name).to_str().unwrap()).to_string(false)
        };
        let output = format!("{} {} https://example.com/", osc(&uri("a.txt"), "a"), osc(&uri("b.txt"), "b"));
        let (workbench, id, cx) = workbench_with_output(&dir, &output, cx);
        let click_twice = |first: usize, second: usize, cx: &mut gpui::VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| {
                assert!(workbench.open_terminal_link(id, 0, first, window, cx));
                assert!(workbench.open_terminal_link(id, 0, second, window, cx));
            });
            cx.run_until_parked();
            workbench.read_with(cx, |workbench, _| ["a.txt", "b.txt"].map(|name| workbench.editors.find("file", &dir.join(name)).is_some()))
        };
        assert_eq!(click_twice(0, 4, cx), [false, false], "a link in the text");
        assert_eq!(click_twice(0, 2, cx), [false, true], "another OSC 8 link");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The last click wins over a scheme prompt too. A second prompt with the same text replaces the first, which then
    /// answers nothing; but a link clicked once the scheme is allowed another way (Settings) asks nothing, and "Allow" on
    /// the earlier prompt keeps the scheme without opening over it.
    #[gpui::test]
    fn a_scheme_allowed_late_does_not_open_over_a_later_click(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-late-allow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let uri = |name: &str| {
            std::fs::write(dir.join(name), "text\n").unwrap();
            Uri::file(dir.join(name).to_str().unwrap()).to_string(false)
        };
        let output = format!("{} {}", osc(&uri("a.txt"), "a"), osc(&uri("b.txt"), "b"));
        let (workbench, id, cx) = workbench_with_output(&dir, &output, cx);
        let set_allowed = |allowed: Value, cx: &mut gpui::VisualTestContext| workbench.update(cx, |workbench, _| workbench.update_setting(ALLOWED_LINK_SCHEMES, allowed));
        set_allowed(json!(["https"]), cx);
        assert!(click(&workbench, id, 0, cx));
        let key = workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.first().expect("a prompt").key);
        set_allowed(json!(["https", "file"]), cx);
        // b waits for the disk when a's "Allow" comes.
        workbench.update_in(cx, |workbench, window, cx| {
            assert!(workbench.open_terminal_link(id, 0, 2, window, cx));
            workbench.run_notification_action(key, 0, window, cx);
        });
        cx.run_until_parked();
        let opened = workbench.read_with(cx, |workbench, _| ["a.txt", "b.txt"].map(|name| workbench.editors.find("file", &dir.join(name)).is_some()));
        assert_eq!(opened, [false, true]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// DEC 2026 keeps the last frame on the screen while the program writes the next: a click opens what the screen
    /// and the hover show, never a target of the frame that is still hidden.
    #[gpui::test]
    fn a_held_frame_keeps_its_links(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-held-{}", std::process::id()));
        let (workbench, id, cx) = workbench_with_output(&dir, &osc("https://example.com/a", "docs"), cx);
        workbench.read_with(cx, |workbench, _| workbench.application_storage.lock().unwrap().set(crate::trusted_domains::STORAGE_KEY, json!(["https://example.com"]).to_string()));
        let link = |target: &str| Some(TerminalLink::Osc(target.into()));
        let output = |text: &str, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| workbench.terminal_data(id, text.as_bytes(), window, cx));
        let hover = |column: usize, cx: &mut gpui::VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| {
                paint_pane(workbench, id);
                workbench.terminal_link_hover(id, 0, column, Modifiers::default(), window, cx);
                workbench.terminal_view.hovered_link.clone().map(|hovered| hovered.link)
            })
        };
        assert_eq!(hover(1, cx), link("https://example.com/a"));
        output(&format!("\x1b[?2026h\x1b[H{} https://example.com/text", osc("https://example.com/b", "docs and more")), cx);
        assert_eq!(hover(2, cx), link("https://example.com/a"), "the pointer moved inside the shown link");
        assert!(click(&workbench, id, 1, cx));
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/a"));

        assert_eq!(hover(8, cx), None, "the hidden link is wider");
        assert!(!click(&workbench, id, 8, cx));
        assert!(!click(&workbench, id, 1, cx), "no hover says what this would open");
        assert!(!click(&workbench, id, 20, cx), "a hidden link in the text");

        output("\x1b[?2026l", cx);
        assert!(click(&workbench, id, 1, cx));
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/b"));

        output("\x1b[2J\x1b[Hhttps://example.com/text\r\n", cx);
        output("\x1b[?2026hmore", cx);
        assert!(click(&workbench, id, 1, cx), "the program did not touch this row");
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/text"));

        // A wrapped link has its text in the rows around the clicked one too.
        let columns = workbench.read_with(cx, |workbench, _| workbench.terminal_view.instance(id).unwrap().term.columns());
        let url = format!("https://example.com/{}", "a".repeat(columns));
        for (row, hidden) in [(0, "\x1b[2;1Hb"), (1, "\x1b[1;20H/b"), (1, "\x1b[1;1H\x1b[2K")] {
            output(&format!("\x1b[?2026l\x1b[2J\x1b[H{url}"), cx);
            let click = |cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| workbench.open_terminal_link(id, row, 1, window, cx));
            assert!(click(cx));
            output("\x1b[?2026h", cx);
            assert!(click(cx), "nothing changed yet");
            output(hidden, cx);
            assert!(!click(cx), "row {row} after {hidden:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// terminalLinkManager.ts `clearActiveLinkHover`: a resize moves the rows, also when it ends a held frame.
    #[gpui::test]
    fn a_resize_drops_the_link_hover(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-resize-{}", std::process::id()));
        let target = "https://example.com/a";
        let (workbench, id, cx) = workbench_with_output(&dir, &osc(target, "docs"), cx);
        cx.simulate_resize(size(px(1024.), px(768.)));
        workbench.update_in(cx, |workbench, window, cx| workbench.show_terminal_tab(window, cx));
        cx.run_until_parked();
        for (width, output) in [(900., String::new()), (800., format!("\x1b[?2026h\x1b[H{}", osc("https://example.com/b", "docs")))] {
            workbench.update_in(cx, |workbench, window, cx| {
                workbench.terminal_link_hover(id, 0, 1, Modifiers::default(), window, cx);
                workbench.hover_modifiers_changed(true, cx);
                workbench.terminal_data(id, output.as_bytes(), window, cx);
            });
            assert!(hovered_cells(&workbench, cx).1);
            let columns = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.terminal_view.instance(id).unwrap().term.columns());
            let before = columns(cx);
            cx.simulate_resize(size(px(width), px(768.)));
            cx.run_until_parked();
            assert_ne!(columns(cx), before);
            assert_eq!(hovered_cells(&workbench, cx), (None, false));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The system opener starts applications, so a `file` target it would get only warns; `localhost`, in any case
    /// (RFC 3986 3.2.2), is this machine.
    #[gpui::test]
    fn an_osc_8_file_link_never_reaches_the_system(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-system-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = |name: &str| {
            std::fs::write(dir.join(name), "echo\n").unwrap();
            Uri::file(dir.join(name).to_str().unwrap()).path
        };
        let (lower, upper) = (path("run.command"), path("other.command"));
        let output = format!("{} {} {}", osc("file://other.example/missing.app", "a"), osc(&format!("file://localhost{lower}"), "b"), osc(&format!("file://LocalHost{upper}"), "c"));
        let (workbench, id, cx) = workbench_with_output(&dir, &output, cx);
        assert!(click(&workbench, id, 0, cx));
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.len()), 1);
        for (column, name) in [(2, "run.command"), (4, "other.command")] {
            assert!(click(&workbench, id, column, cx));
            assert!(workbench.read_with(cx, |workbench, _| workbench.editors.find("file", &dir.join(name)).is_some()), "{name}");
        }
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.len()), 1);
        assert_eq!(cx.opened_url(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A scheme has no case (RFC 3986 3.1): in capitals it gets the checks of the same scheme, not the system opener.
    #[gpui::test]
    fn an_osc_8_scheme_in_capitals_gets_the_same_checks(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-capitals-{}", std::process::id()));
        let output = format!("{} {}", osc("FILE://other.example/missing.app", "a"), osc("HTTPS://example.com/A", "b"));
        let (workbench, id, cx) = workbench_with_output(&dir, &output, cx);
        let messages = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.iter().map(|item| item.message.raw.clone()).collect::<Vec<_>>());
        assert!(click(&workbench, id, 0, cx));
        assert!(matches!(&messages(cx)[..], [message] if message.starts_with("Unable to open")), "{:?}", messages(cx));
        assert!(click(&workbench, id, 2, cx));
        assert_eq!((messages(cx).len(), cx.opened_url()), (1, None), "the trusted domains prompt holds it back");
        workbench.read_with(cx, |workbench, _| workbench.application_storage.lock().unwrap().set(crate::trusted_domains::STORAGE_KEY, json!(["https://example.com"]).to_string()));
        assert!(click(&workbench, id, 2, cx));
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/A"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// terminalLinkManager.ts `linkHandler.activate` throws without a scheme.
    #[gpui::test]
    fn an_osc_8_link_without_a_scheme_opens_nothing(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-no-scheme-{}", std::process::id()));
        let (workbench, id, cx) = workbench_with_output(&dir, &osc("example.com", "docs"), cx);
        assert!(click(&workbench, id, 0, cx));
        assert_eq!(cx.opened_url(), None);
        assert!(workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.is_empty()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// terminalLinkOpeners.ts `_openFileSchemeLink`: a file opens in an editor at the line of its suffix.
    #[gpui::test]
    fn an_osc_8_file_link_opens_an_editor(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("terminal-links-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a b.txt");
        std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let uri = format!("{}#2", Uri::file(file.to_str().unwrap()).to_string(false));
        let (workbench, id, cx) = workbench_with_output(&dir, &osc(&uri, "notes"), cx);
        assert!(click(&workbench, id, 0, cx));
        assert_eq!(cx.opened_url(), None);
        let line = workbench.update(cx, |workbench, _| workbench.editors.active_mut().expect("an editor").selections[0].head.line);
        assert_eq!(line, 1, "the second line, from 0");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// window.test.ts `registerTerminalLinkProvider`: the hovered line goes to the host, the link it answers covers
    /// its UTF-16 range and a click activates it.
    #[gpui::test]
    fn extension_link_providers_answer_the_hovered_line(cx: &mut gpui::TestAppContext) {
        let app_root = std::path::Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (sender, messages) = std::sync::mpsc::channel();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(sender), cx));
        let id = workbench.update_in(cx, |workbench, window, cx| {
            let launch = crate::terminal::ShellLaunchConfig { extension_pty: true, cwd: std::env::temp_dir(), ..Default::default() };
            let id = workbench.add_terminal(launch, None, window, cx);
            paint_pane(workbench, id);
            workbench.terminal_data(id, "go \u{1F980} run:task now".as_bytes(), window, cx);
            let start = exthost::session::ForwardedRequest { req: 1, proxy: "MainThreadTerminalService", method: "$startLinkProvider".into(), args: Vec::new() };
            drop(workbench.handle_terminal_request(start, window, cx));
            id
        });
        cx.run_until_parked();
        let _ = messages.try_iter().count();
        workbench.update_in(cx, |workbench, window, cx| workbench.terminal_link_hover(id, 0, 7, Modifiers::default(), window, cx));
        let asked = messages.try_iter().find(|message| message.method == "$provideLinks").expect("asked the host");
        assert_eq!(asked.args, [json!(id), json!("go \u{1F980} run:task now")]);
        // The crab is two UTF-16 code units: "run:task" starts at 6.
        let _ = asked.reply.expect("a call").send(Ok(json!([{ "id": 3, "startIndex": 6, "length": 8, "label": "Run task" }])));
        cx.run_until_parked();
        let hovered = workbench.read_with(cx, |workbench, _| workbench.terminal_view.hovered_link.clone()).expect("the extension link");
        assert_eq!(hovered.link, TerminalLink::Extension { instance: id, id: 3, text: "run:task".into(), label: Some("Run task".into()) });
        assert_eq!((hovered.cells[0], *hovered.cells.last().unwrap()), ((0, 6), (0, 13)));
        // terminalLinkManager.ts `_showHover`: the hover's link activates the link, its href is never opened.
        workbench.update_in(cx, |workbench, window, cx| workbench.open_hover_link("run:task", window, cx));
        let activated = messages.try_iter().find(|message| message.method == "$activateLink").expect("the hover link activated");
        assert_eq!(activated.args, [json!(id), json!(3)]);
        assert!(workbench.update_in(cx, |workbench, window, cx| workbench.open_terminal_link(id, 0, 7, window, cx)));
        let activated = messages.try_iter().find(|message| message.method == "$activateLink").expect("activated");
        assert_eq!(activated.args, [json!(id), json!(3)]);

        // An answer that arrives while DEC 2026 holds the frame leaves the hover of the OSC 8 link on the screen.
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.terminal_data(id, format!("\x1b[2J\x1b[H{}", osc("https://example.com/a", "docs")).as_bytes(), window, cx);
            workbench.terminal_link_hover(id, 0, 1, Modifiers::default(), window, cx);
            workbench.terminal_data(id, b"\x1b[?2026h\x1b[2J", window, cx);
        });
        let asked = messages.try_iter().find(|message| message.method == "$provideLinks").expect("asked the host");
        let _ = asked.reply.expect("a call").send(Ok(json!([])));
        cx.run_until_parked();
        let hovered = workbench.read_with(cx, |workbench, _| workbench.terminal_view.hovered_link.clone()).expect("the OSC 8 link");
        assert_eq!(hovered.link, TerminalLink::Osc("https://example.com/a".into()));
    }
}
