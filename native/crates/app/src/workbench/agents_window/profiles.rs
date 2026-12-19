use super::*;
use rscode_agent::settings::{Profiles, Route};
use std::cell::RefCell;
use std::collections::HashMap;

const STORE: &str = "rustcoder-agent://providers/v1";
const DEFAULT_NAMES: [&str; 2] = ["Trusted", "Untrusted"];
const DEFAULT_SUFFIX: &str = "-untrusted";
const NAME: usize = 6;
const SUFFIX: usize = 8;
const FORM_FIELDS: [&[usize]; 2] = [&[NAME, 0, 1, 2], &[NAME + 1, 3, 4, 5, SUFFIX]];

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Groups {
    names: [String; 2],
    suffix: String,
}

impl Default for Groups {
    fn default() -> Self {
        Self {
            names: DEFAULT_NAMES.map(str::to_owned),
            suffix: DEFAULT_SUFFIX.into(),
        }
    }
}

impl Groups {
    fn name(&self, profile: usize) -> &str {
        match self.names[profile].trim() {
            "" => DEFAULT_NAMES[profile],
            value => value,
        }
    }

    fn suffix(&self) -> &str {
        match self.suffix.trim() {
            "" => DEFAULT_SUFFIX,
            value => value,
        }
    }

    fn normalized(&self) -> Self {
        Self {
            names: [self.name(0).into(), self.name(1).into()],
            suffix: self.suffix().into(),
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SavedProfiles {
    fields: [String; 6],
    #[serde(default)]
    groups: Groups,
}

impl gpui::Global for SavedProfiles {}

impl From<Profiles> for SavedProfiles {
    fn from(data: Profiles) -> Self {
        Self { fields: data.fields, groups: Groups::default() }
    }
}

impl SavedProfiles {
    fn decode(bytes: &[u8]) -> Result<Self, String> {
        // The original v1 keyring entry was the bare six-element array.
        let mut saved = serde_json::from_slice::<Self>(bytes)
            .or_else(|_| serde_json::from_slice(bytes).map(|fields| Self::from(Profiles { fields })))
            .map_err(|_| "Invalid saved provider settings".to_owned())?;
        saved.groups = saved.groups.normalized();
        Ok(saved)
    }
}

pub(super) fn is_untrusted(id: &str) -> bool {
    id.starts_with("session-public-")
}

#[derive(Default)]
enum Catalog {
    #[default]
    Idle,
    Loading,
    Ready(Vec<String>),
    Failed(String),
}

fn model_field(profile: usize) -> usize {
    profile * 3 + 2
}

fn shared_endpoint(data: &Profiles) -> bool {
    let other = data.fields[3].trim();
    other.is_empty() || other.trim_end_matches('/') == data.fields[0].trim().trim_end_matches('/')
}

fn catalog_endpoint(edit: &Profiles, profile: usize) -> (String, Option<String>) {
    let shared = shared_endpoint(edit);
    let url = if profile == 0 || shared { 0 } else { 3 };
    let key = if profile == 0 || (shared && !edit.enabled()) { 1 } else { 4 };
    let key = edit.fields[key].trim();
    (edit.fields[url].trim().into(), (!key.is_empty()).then(|| key.to_owned()))
}

fn push_unique(out: &mut Vec<String>, value: &str) {
    if !value.is_empty() && !out.iter().any(|model| model == value) {
        out.push(value.to_owned());
    }
}

fn shim_id(model: &str, suffix: &str) -> String {
    if model.ends_with(suffix) { model.into() } else { format!("{model}{suffix}") }
}

fn model_options(edit: &Profiles, profile: usize, catalog: &Catalog, suffix: &str) -> Vec<String> {
    let current = edit.fields[model_field(profile)].trim();
    let mut out = Vec::new();
    if let Catalog::Ready(models) = catalog {
        if profile == 1 && shared_endpoint(edit) {
            for model in models {
                push_unique(&mut out, &shim_id(model, suffix));
            }
        }
        for model in models {
            push_unique(&mut out, model);
        }
    }
    if !current.is_empty() && !out.iter().any(|model| model == current) {
        out.insert(0, current.to_owned());
    }
    out
}

// Only distinct endpoints need a picker label -> (group, provider ID) lookup.
type CatalogRoutes = HashMap<String, (bool, String)>;

fn merge_catalog(
    data: &Profiles,
    suffix: &str,
    trusted: Vec<String>,
    untrusted: Option<Result<Vec<String>, String>>,
    routes: &mut CatalogRoutes,
) -> Vec<String> {
    let mut out = Vec::new();
    let shared = shared_endpoint(data);
    for model in trusted.into_iter().filter(|id| !id.is_empty()) {
        if shared {
            push_unique(&mut out, &model);
            if data.enabled() {
                push_unique(&mut out, &shim_id(&model, suffix));
            }
        } else if !routes.get(&model).is_some_and(|(second, _)| *second) {
            push_unique(&mut out, &model);
            routes.insert(model.clone(), (false, model));
        }
    }
    if !data.enabled() {
        return out;
    }
    let configured = data.fields[5].trim();
    let models = untrusted.and_then(Result::ok).unwrap_or_default();
    if shared {
        push_unique(&mut out, configured);
        for model in models.into_iter().filter(|id| !id.is_empty()) {
            push_unique(&mut out, &shim_id(&model, suffix));
            push_unique(&mut out, &model);
        }
        return out;
    }

    let mut second = Vec::new();
    push_unique(&mut second, configured);
    for model in models {
        push_unique(&mut second, &model);
    }
    let primary = data.fields[2].trim();
    for model in &second {
        // Reserve real IDs before assigning a display suffix to overlapping names.
        let mut label = model.clone();
        while label == primary
            || routes.get(&label).is_some_and(|(other, id)| !*other || id != model)
            || (&label != model && second.contains(&label))
        {
            label.push_str(suffix);
        }
        routes.insert(label.clone(), (true, model.clone()));
        out.push(label);
    }
    out
}

/// Compatibility entry point for callers that only have the original six fields.
pub(super) fn merged_models(
    data: &Profiles,
    trusted: Vec<String>,
    untrusted: Option<Result<Vec<String>, String>>,
) -> Vec<String> {
    merge_catalog(data, DEFAULT_SUFFIX, trusted, untrusted, &mut HashMap::new())
}

#[derive(Default)]
pub(super) struct Routing {
    pub data: Profiles,
    pub edit: Option<Profiles>,
    pub busy: bool,
    pub active: String,
    pub selected: HashMap<String, String>,
    /// Picker history only. A chat's route is scoped to its own session ID.
    pub last_model: Option<String>,
    groups: Groups,
    draft: Groups,
    catalog_routes: RefCell<CatalogRoutes>,
    profile: usize,
    field: usize,
    replace: bool,
    notice: String,
    show_models: bool,
    model_highlight: usize,
    model_scroll: ScrollHandle,
    catalogs: [Catalog; 2],
    request_ids: [u64; 2],
}

impl Routing {
    pub(super) fn group_name(&self, second: bool) -> &str {
        self.groups.name(usize::from(second))
    }

    pub(super) fn suffix(&self) -> &str {
        self.groups.suffix()
    }

    pub(super) fn merged_models(
        &self,
        trusted: Vec<String>,
        untrusted: Option<Result<Vec<String>, String>>,
    ) -> Vec<String> {
        if shared_endpoint(&self.data) && self.suffix() == DEFAULT_SUFFIX {
            return merged_models(&self.data, trusted, untrusted);
        }
        // Refreshes must not reassign a label already selected by another chat.
        let mut routes = self.catalog_routes.borrow_mut();
        routes.retain(|label, _| self.selected.values().any(|selected| selected == label));
        merge_catalog(&self.data, self.suffix(), trusted, untrusted, &mut routes)
    }

    fn apply(&mut self, saved: SavedProfiles) {
        if self.data.fields != saved.fields || self.suffix() != saved.groups.suffix() {
            self.selected.clear();
            self.last_model = None;
            self.catalog_routes.get_mut().clear();
        }
        self.data.fields = saved.fields;
        self.groups = saved.groups;
    }

    pub fn load(cx: &mut Context<AgentsWindow>) -> Self {
        cx.observe_global::<SavedProfiles>(|this, cx| {
            let saved = cx.global::<SavedProfiles>();
            if this.routes.data.fields != saved.fields || this.routes.groups != saved.groups {
                this.routes.apply(saved.clone());
                let editing = this.routes.edit.is_some();
                this.routes.close_editor();
                if editing {
                    this.routes.notice = "Settings changed in another view. Reopen to edit.".into();
                }
                this.sync_profile();
                cx.notify();
            }
        })
        .detach();
        if let Some(saved) = cx.try_global::<SavedProfiles>() {
            let mut routes = Self::default();
            routes.apply(saved.clone());
            return routes;
        }
        let read = cx.read_credentials(STORE);
        let fallback = cx.background_executor().spawn(async { Profiles::load() });
        cx.spawn(async move |weak, cx| {
            let mut notice = String::new();
            let data = match read.await {
                Ok(Some((_, bytes))) => SavedProfiles::decode(&bytes),
                Ok(None) => fallback.await.map(SavedProfiles::from),
                Err(_) => {
                    notice = "Keyring unavailable · using environment / settings.json".into();
                    fallback.await.map(SavedProfiles::from)
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.routes.busy = false;
                match cx.try_global::<SavedProfiles>().cloned().map(Ok).unwrap_or(data) {
                    Ok(saved) => {
                        this.routes.apply(saved);
                        this.routes.notice = notice;
                    }
                    Err(e) => this.routes.notice = e,
                }
                this.sync_profile();
                cx.notify();
            });
        })
        .detach();
        Self { busy: true, ..Default::default() }
    }

    fn selection(&self, id: &str) -> Option<&str> {
        self.selected.get(id).map(|m| m.trim()).filter(|m| !m.is_empty())
    }

    pub fn model_for_session(&self, id: &str) -> Result<String, String> {
        if let Some(model) = self.selection(id) {
            return Ok(model.to_owned());
        }
        self.resolve(is_untrusted(id)).map(|(_, _, model)| model)
    }

    pub(super) fn is_untrusted_model(&self, model: &str) -> bool {
        let model = model.trim();
        if model.is_empty() {
            return false;
        }
        if let Some((second, _)) = self.catalog_routes.borrow().get(model) {
            return *second;
        }
        model.ends_with(self.suffix())
            || (self.data.enabled()
                && model == self.data.fields[5].trim()
                && model != self.data.fields[2].trim())
    }

    pub fn untrusted_session(&self, id: &str) -> bool {
        if let Some(model) = self.selection(id) {
            return self.is_untrusted_model(model);
        }
        is_untrusted(id)
            || (shared_endpoint(&self.data) && self.data.fields[2].trim().ends_with(self.suffix()))
    }

    pub fn resolve_model(&self, model: &str) -> Result<Route, String> {
        let model = model.trim();
        let second = self.is_untrusted_model(model);
        // A shared shim accepts suffixed IDs verbatim, including in single-key setups.
        let shim = shared_endpoint(&self.data) && !self.data.enabled() && model.ends_with(self.suffix());
        let (provider, key, configured) = self.resolve(second && !shim)?;
        let chosen = if model.is_empty() {
            configured
        } else {
            self.catalog_routes.borrow().get(model)
                .map(|(_, id)| id.clone())
                .unwrap_or_else(|| model.into())
        };
        Ok((provider.with_model(&chosen)?, key, chosen))
    }

    pub fn resolve_session(&self, id: &str) -> Result<Route, String> {
        if let Some(model) = self.selection(id) {
            return self.resolve_model(model);
        }
        // Legacy public chats keep their own credentials even when they inherit the first ID.
        if !is_untrusted(id) && self.untrusted_session(id) {
            return self.resolve_model(&self.data.fields[2]);
        }
        self.resolve(is_untrusted(id))
    }

    pub fn resolve(&self, public: bool) -> Result<Route, String> {
        self.data.route(public)
    }

    fn invalidate_catalog(&mut self, profile: usize) {
        self.request_ids[profile] = self.request_ids[profile].wrapping_add(1);
        self.catalogs[profile] = Catalog::Idle;
    }

    fn begin_edit(&mut self) {
        self.edit = Some(self.data.clone());
        self.draft = self.groups.clone();
        self.show_models = false;
        self.select_profile(0);
        self.notice.clear();
    }

    fn close_editor(&mut self) {
        self.edit = None;
        self.show_models = false;
        self.notice.clear();
        for profile in 0..2 {
            self.invalidate_catalog(profile);
        }
    }

    fn focus_field(&mut self, field: usize) {
        self.field = field;
        self.replace = true;
    }

    fn select_profile(&mut self, profile: usize) {
        self.profile = profile;
        if self.show_models {
            self.focus_field(model_field(profile));
            self.highlight_current();
        } else {
            self.focus_field(NAME + profile);
        }
    }

    fn next_field(&mut self, reverse: bool) {
        let fields = FORM_FIELDS[self.profile];
        let index = fields.iter().position(|i| *i == self.field).unwrap_or(0);
        let step = if reverse { fields.len() - 1 } else { 1 };
        self.focus_field(fields[(index + step) % fields.len()]);
    }

    fn update_field(&mut self, text: Option<&str>) {
        let Some(edit) = self.edit.as_mut() else { return };
        let field = self.field;
        let value = match field {
            0..=5 => &mut edit.fields[field],
            SUFFIX => &mut self.draft.suffix,
            _ => &mut self.draft.names[field - NAME],
        };
        if self.replace {
            value.clear();
        }
        if let Some(text) = text {
            value.push_str(text);
        } else {
            value.pop();
        }
        self.replace = false;
        self.notice.clear();
        match field {
            0 | 1 => {
                self.invalidate_catalog(0);
                self.invalidate_catalog(1);
            }
            3 | 4 => self.invalidate_catalog(1),
            _ => {}
        }
    }

    fn options(&self) -> Vec<String> {
        let Some(edit) = &self.edit else { return Vec::new() };
        model_options(edit, self.profile, &self.catalogs[self.profile], self.draft.suffix())
    }

    fn highlight_current(&mut self) {
        let Some(edit) = &self.edit else { return };
        let current = edit.fields[model_field(self.profile)].trim();
        self.model_highlight = self.options().iter().position(|id| id == current).unwrap_or(0);
        self.model_scroll.scroll_to_item(self.model_highlight);
    }

    fn toggle_models(&mut self) {
        self.show_models = !self.show_models;
        self.focus_field(model_field(self.profile));
        if self.show_models {
            self.highlight_current();
        }
    }

    fn choose_model(&mut self, choice: &str) {
        if self.busy || !self.show_models { return; }
        if let Some(edit) = self.edit.as_mut() {
            edit.fields[model_field(self.profile)] = choice.into();
        }
        self.notice.clear();
        self.toggle_models();
    }

    fn check_endpoint(&self, profile: usize, url: &str, key: Option<&str>) -> Result<(), String> {
        let Some(key) = key else { return Ok(()) };
        let provider = rscode_agent::provider::Provider::new(url, "model")?;
        for old in 0..2 {
            let (old_url, old_key) = catalog_endpoint(&self.data, old);
            if old_key.as_deref() == Some(key)
                && let Ok(previous) = rscode_agent::provider::Provider::new(&old_url, "model")
                && provider.chat_url() != previous.chat_url()
            {
                return Err(format!("Replace the {} key before changing its endpoint", self.draft.name(profile)));
            }
        }
        Ok(())
    }

    fn validated_draft(&self, edit: &Profiles) -> Result<SavedProfiles, String> {
        let groups = self.draft.normalized();
        if groups.suffix.chars().any(char::is_whitespace) {
            return Err("Use a model suffix without spaces.".into());
        }
        for profile in 0..2 {
            if profile == 1 && !edit.enabled() { continue; }
            if profile == 1 && edit.fields[1].trim() == edit.fields[4].trim() {
                return Err(format!("Use a separate key for {}", groups.name(1)));
            }
            edit.route(profile == 1)?;
            let (url, key) = catalog_endpoint(edit, profile);
            self.check_endpoint(profile, &url, key.as_deref())?;
        }
        Ok(SavedProfiles { fields: edit.fields.clone(), groups })
    }
}

impl AgentsWindow {
    pub(super) fn sync_profile(&mut self) {
        self.model_picker = None;
        self.model = self.routes.model_for_session(&self.routes.active)
            .unwrap_or_else(|_| "Check provider settings".into());
    }

    pub(super) fn open_provider_settings(&mut self, cx: &mut Context<Self>) {
        if self.routes.busy { return; }
        self.model_picker = None;
        self.modes.dismiss();
        self.routes.begin_edit();
        cx.notify();
    }

    fn start_model_fetch(&mut self, profile: usize, cx: &mut Context<Self>) {
        let Some(edit) = self.routes.edit.as_ref() else { return };
        let (url, key) = catalog_endpoint(edit, profile);
        let provider = self.routes.check_endpoint(profile, &url, key.as_deref())
            .and_then(|_| rscode_agent::provider::Provider::new(&url, "model"));
        self.routes.invalidate_catalog(profile);
        let seq = self.routes.request_ids[profile];
        let provider = match provider {
            Ok(provider) => provider,
            Err(err) => {
                self.routes.catalogs[profile] = Catalog::Failed(err);
                return;
            }
        };
        self.routes.catalogs[profile] = Catalog::Loading;
        let task = cx.background_executor().spawn(async move {
            rscode_agent::model_catalog::load(&provider, key.as_deref())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.routes.request_ids[profile] != seq { return; }
                this.routes.catalogs[profile] = match result {
                    Ok(models) => Catalog::Ready(models),
                    Err(err) => Catalog::Failed(err),
                };
                if this.routes.show_models && this.routes.profile == profile {
                    this.routes.highlight_current();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_provider_view(&mut self, profile: Option<usize>, cx: &mut Context<Self>) {
        if self.routes.busy { return; }
        if let Some(profile) = profile {
            self.routes.select_profile(profile);
        } else {
            self.routes.toggle_models();
        }
        let profile = self.routes.profile;
        if self.routes.show_models && matches!(self.routes.catalogs[profile], Catalog::Idle) {
            self.start_model_fetch(profile, cx);
        }
        cx.notify();
    }

    pub(super) fn profile_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.routes.busy || self.routes.edit.is_none() { return; }
        let key = &event.keystroke;
        let ctrl = key.modifiers.control || key.modifiers.platform;
        let name = key.key.as_str();
        let profile = self.routes.profile;
        if self.routes.show_models {
            match name {
                "escape" => self.routes.toggle_models(),
                "tab" | "left" | "right" => self.update_provider_view(Some(1 - profile), cx),
                "up" | "down" => {
                    let len = self.routes.options().len();
                    if len > 0 {
                        let step = if name == "down" { 1 } else { len - 1 };
                        self.routes.model_highlight = (self.routes.model_highlight + step) % len;
                        self.routes.model_scroll.scroll_to_item(self.routes.model_highlight);
                    }
                }
                "enter" => {
                    if let Some(choice) = self.routes.options().get(self.routes.model_highlight) {
                        self.routes.choose_model(choice);
                    }
                }
                _ => return,
            }
        } else {
            match name {
                "escape" => self.routes.close_editor(),
                "tab" if ctrl => self.update_provider_view(Some(1 - profile), cx),
                "enter" | "up" | "down" if self.routes.field == model_field(profile) => {
                    self.update_provider_view(None, cx);
                }
                "tab" | "enter" => self.routes.next_field(key.modifiers.shift),
                "a" if ctrl => self.routes.replace = true,
                "backspace" | "delete" => self.routes.update_field(None),
                _ => {
                    let text = if ctrl && name == "v" {
                        cx.read_from_clipboard().and_then(|c| c.text()).map(|s| s.trim().to_owned())
                    } else if !ctrl {
                        key.key_char.clone()
                    } else {
                        None
                    };
                    if let Some(text) = text.filter(|s| valid_input(s)) {
                        self.routes.update_field(Some(&text));
                    }
                }
            }
        }
        cx.notify();
    }

    fn save_profiles(&mut self, cx: &mut Context<Self>) {
        if self.routes.busy { return; }
        let Some(edit) = self.routes.edit.as_ref() else { return };
        let saved = match self.routes.validated_draft(edit) {
            Ok(saved) => saved,
            Err(message) => {
                self.routes.notice = message;
                cx.notify();
                return;
            }
        };
        let task = cx.write_credentials(STORE, "profiles", &serde_json::to_vec(&saved).unwrap());
        self.routes.busy = true;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let ok = task.await.is_ok();
            let _ = weak.update(cx, |this, cx| {
                this.routes.busy = false;
                if ok {
                    this.routes.apply(saved.clone());
                    this.routes.close_editor();
                    cx.set_global(saved);
                    this.sync_profile();
                } else {
                    this.routes.notice = "Could not save. Unlock your desktop keyring and retry.".into();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_profiles(&mut self, cx: &mut Context<Self>) {
        if !self.routes.busy {
            self.routes.close_editor();
            cx.notify();
        }
    }

    pub(super) fn provider_bar(&self, c: AgentsColors, running: bool, cx: &Context<Self>) -> Div {
        let state = &self.routes;
        let public = state.untrusted_session(&state.active);
        let mut panel = div().flex().flex_col().gap(px(5.)).text_size(px(12.)).text_color(c.foreground);
        if !state.notice.is_empty() && (state.edit.is_some() || !state.notice.starts_with("Keyring unavailable")) {
            panel = panel.child(state.notice.clone());
        }
        if state.busy {
            return panel.child("Loading providers…");
        }
        let mut row = div().flex().flex_wrap().gap(px(8.)).items_center().child(
            div()
                .id("provider-profile-label")
                .text_color(if public { c.description } else { c.new_session_fg })
                .child(state.group_name(public).to_owned()),
        );
        if !running {
            row = row.child(
                div()
                    .id("provider-settings")
                    .role(Role::Button)
                    .cursor_pointer()
                    .text_color(c.description)
                    .aria_label("Provider settings")
                    .hover(move |d| d.text_color(c.foreground))
                    .child(if self.workspace_owner.is_none() { "Settings" } else { "Provider settings" })
                    .on_click(cx.listener(|this, _, _, cx| this.open_provider_settings(cx))),
            );
        }
        panel.child(row)
    }

    pub(super) fn provider_popup(
        &self,
        w: &Workbench,
        c: AgentsColors,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let state = &self.routes;
        let edit = state.edit.as_ref()?;
        let error_color = w.theme.color("errorForeground").unwrap_or(gpui::rgb(0xf48771));
        let mut tabs = div().flex().flex_none().gap(px(6.));
        for profile in 0..2 {
            let active = state.profile == profile;
            tabs = tabs.child(
                div()
                    .id(("provider-group", profile))
                    .role(Role::Button)
                    .flex_1().min_w_0().px(px(12.)).py(px(7.)).rounded(px(6.))
                    .overflow_hidden().whitespace_nowrap().text_ellipsis()
                    .cursor_pointer()
                    .bg(if active { c.active_selection_bg } else { c.sidebar_bg })
                    .text_color(if active { c.active_selection_fg } else { c.description })
                    .when(!active, |tab| tab.hover(move |d| d.bg(c.hover)))
                    .child(state.draft.name(profile).to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_provider_view(Some(profile), cx);
                    })),
            );
        }
        let header = div()
            .flex().flex_none().items_center().gap(px(8.))
            .child(
                div().flex_1().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD)
                    .child(if state.show_models { "Models" } else { "Provider settings" }),
            )
            .child(
                div()
                    .id("provider-models")
                    .role(Role::Button)
                    .cursor_pointer().rounded(px(6.)).px(px(10.)).py(px(5.))
                    .bg(c.new_session_bg).text_color(c.new_session_fg)
                    .border_1().border_color(c.new_session_border)
                    .hover(move |d| d.bg(c.new_session_hover))
                    .child(if state.show_models { "Back to settings · Esc" } else { "Models" })
                    .on_click(cx.listener(|this, _, _, cx| this.update_provider_view(None, cx))),
            )
            .when(!state.show_models, |header| header.child(
                div().id("provider-close").role(Role::Button).cursor_pointer()
                    .rounded(px(5.)).px(px(8.)).py(px(4.)).text_size(px(12.))
                    .hover(move |d| d.bg(c.hover)).child("Close · Esc")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_profiles(cx))),
            ));
        let body = if state.show_models {
            model_menu(edit, state, c, error_color, cx)
        } else {
            provider_form(edit, state, c, error_color, cx)
        };
        let panel = div()
            .id("provider-popup")
            .w_full().max_w(px(640.)).h(px(510.)).max_h(gpui::relative(0.92))
            .flex().flex_col().gap(px(14.)).p(px(18.))
            .rounded(px(SURFACE_RADIUS)).overflow_hidden()
            .bg(c.window_bg).border_1().border_color(c.border)
            .text_color(c.foreground).text_size(px(13.)).line_height(px(20.))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::rgba(0x00000066).into(),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(32.),
                spread_radius: px(0.),
                inset: false,
            }])
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(header)
            .child(tabs)
            .child(body);
        Some(
            div()
                .id("provider-overlay")
                .absolute().inset_0().size_full().occlude()
                .flex().items_center().justify_center().p(px(14.))
                .bg(gpui::rgba(0x00000080))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.cancel_profiles(cx);
                }))
                .child(panel)
                .into_any_element(),
        )
    }
}

fn valid_input(text: &str) -> bool {
    !text.is_empty() && text.len() < 8192 && !text.chars().any(char::is_control)
}

fn provider_form(
    edit: &Profiles,
    state: &Routing,
    c: AgentsColors,
    error_color: Rgba,
    cx: &Context<AgentsWindow>,
) -> Div {
    let profile = state.profile;
    let mut form = div()
        .id("provider-form")
        .flex_1().min_h_0().flex().flex_col().gap(px(10.))
        .p(px(12.)).rounded(px(10.)).bg(c.sidebar_bg)
        .border_1().border_color(c.stroke()).overflow_y_scroll()
        .child(
            div().text_size(px(12.)).text_color(c.description).child(if profile == 0 {
                "Default provider for new chats.".to_owned()
            } else {
                format!("A separate key enables this group. Empty URL or model uses {}.", state.draft.name(0))
            }),
        );
    for &i in FORM_FIELDS[profile] {
        let (label, value, placeholder) = match i {
            0 | 3 => ("Base URL", &edit.fields[i], if i == 3 { "Use first URL" } else { "Not set" }),
            1 | 4 => ("API key", &edit.fields[i], "Optional"),
            2 | 5 => ("Model ID", &edit.fields[i], if i == 5 { "Use first model" } else { "Not set" }),
            SUFFIX => ("Model suffix", &state.draft.suffix, DEFAULT_SUFFIX),
            _ => ("Group name", &state.draft.names[profile], DEFAULT_NAMES[profile]),
        };
        let masked = matches!(i, 1 | 4);
        let field = div()
            .id(("provider-field", i))
            .role(Role::Button).aria_label(label)
            .flex_1().min_w_0().h(px(32.)).px(px(8.)).rounded(px(6.))
            .flex().items_center().bg(c.input).border_1()
            .border_color(if state.field == i { c.primary_bg } else { c.border })
            .text_size(px(12.))
            .text_color(if value.is_empty() { c.description } else { c.foreground })
            .cursor_text().overflow_hidden().whitespace_nowrap().text_ellipsis()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.routes.focus_field(i);
                cx.notify();
            }))
            .child(if value.is_empty() {
                placeholder.to_owned()
            } else if masked {
                "••••••••".to_owned()
            } else {
                value.clone()
            });
        let mut row = div().flex().flex_none().items_center().gap(px(8.))
            .child(div().w(px(100.)).flex_none().text_size(px(12.)).text_color(c.description).child(label))
            .child(field);
        if masked {
            row = row.child(
                div().id(("provider-paste", i)).role(Role::Button)
                    .cursor_pointer().flex_none().rounded(px(6.)).px(px(8.)).py(px(6.))
                    .text_size(px(12.)).bg(c.new_session_bg).text_color(c.new_session_fg)
                    .border_1().border_color(c.new_session_border)
                    .hover(move |d| d.bg(c.new_session_hover)).child("Paste")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.routes.busy { return; }
                        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
                            && valid_input(text.trim())
                        {
                            this.routes.focus_field(i);
                            this.routes.update_field(Some(text.trim()));
                            this.routes.replace = true;
                            cx.notify();
                        }
                    })),
            );
        }
        form = form.child(row);
    }
    div().flex_1().min_h_0().flex().flex_col().gap(px(10.))
        .child(form)
        .when(!state.notice.is_empty(), |body| body.child(
            div().text_size(px(12.)).text_color(error_color).child(state.notice.clone()),
        ))
        .child(
            div().flex().flex_none().items_center().gap(px(8.)).text_size(px(12.))
                .child(div().flex_1().min_w_0().text_color(c.description)
                    .child("Saved in desktop keyring · Click to replace · Tab for next field"))
                .child(
                    div().id("profiles-cancel").role(Role::Button).cursor_pointer()
                        .rounded(px(6.)).px(px(10.)).py(px(6.))
                        .hover(move |d| d.bg(c.hover)).child("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_profiles(cx))),
                )
                .child(
                    div().id("profiles-save").role(Role::Button).cursor_pointer()
                        .rounded(px(6.)).px(px(12.)).py(px(6.))
                        .bg(c.primary_bg).text_color(c.primary_fg).hover(move |d| d.bg(c.primary_hover))
                        .child(if state.busy { "Saving…" } else { "Save" })
                        .on_click(cx.listener(|this, _, _, cx| this.save_profiles(cx))),
                ),
        )
}

fn model_menu(
    edit: &Profiles,
    state: &Routing,
    c: AgentsColors,
    error_color: Rgba,
    cx: &Context<AgentsWindow>,
) -> Div {
    let profile = state.profile;
    let options = state.options();
    let current = edit.fields[model_field(profile)].trim();
    let mut status = div().flex().flex_none().items_center().gap(px(8.))
        .text_size(px(12.)).text_color(c.description);
    status = match &state.catalogs[profile] {
        Catalog::Idle | Catalog::Loading => status.child("Loading models…"),
        Catalog::Failed(err) => status
            .child(div().flex_1().text_color(error_color).child(format!("Could not load models: {err}")))
            .child(
                div().id(("provider-models-retry", profile)).role(Role::Button)
                    .cursor_pointer().text_color(c.foreground).child("Retry")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.start_model_fetch(profile, cx);
                        cx.notify();
                    })),
            ),
        Catalog::Ready(models) => {
            let (url, _) = catalog_endpoint(edit, profile);
            status.child(format!("{} models from {url}", models.len()))
        }
    };
    let mut list = div()
        .id(("provider-model-list", profile))
        .flex_1().min_h_0().flex().flex_col()
        .overflow_y_scroll().track_scroll(&state.model_scroll)
        .rounded(px(6.)).border_1().border_color(c.border).bg(c.sidebar_bg);
    for (i, option) in options.into_iter().enumerate() {
        let active = option == current;
        let highlighted = state.model_highlight == i;
        list = list.child(
            div().id(("provider-model-option", i)).role(Role::Button)
                .flex_none().cursor_pointer().px(px(10.)).py(px(6.)).text_size(px(12.))
                .when(highlighted, |d| d.bg(c.primary_bg).text_color(c.primary_fg))
                .when(!highlighted, |d| d.hover(move |h| h.bg(c.hover)))
                .child(if active { format!("{option} · Current") } else { option.clone() })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.routes.choose_model(&option);
                    cx.notify();
                })),
        );
    }
    div().flex_1().min_h_0().flex().flex_col().gap(px(8.))
        .child(status)
        .child(list)
        .child(div().text_size(px(12.)).text_color(c.description)
            .child("Tab switches groups · Enter selects · Esc returns to edit a custom ID"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profiles(url: &str, model: &str) -> Profiles {
        Profiles {
            fields: ["https://first.test/v1", "first-key", "model-a", url, "second-key", model]
                .map(str::to_owned),
        }
    }

    fn routes(url: &str, model: &str) -> Routing {
        Routing { data: profiles(url, model), ..Default::default() }
    }

    #[test]
    fn legacy_credentials_and_metadata_round_trip() {
        let data = profiles("", "model-b");
        let mut state = Routing::default();
        state.apply(SavedProfiles::decode(&serde_json::to_vec(&data.fields).unwrap()).unwrap());
        assert_eq!(state.group_name(false), "Trusted");
        assert_eq!(state.group_name(true), "Untrusted");
        assert_eq!(state.suffix(), "-untrusted");
        state.begin_edit();
        state.update_field(Some(" Work "));
        state.select_profile(1);
        state.update_field(Some("Public"));
        state.next_field(true);
        state.update_field(Some("-cheap"));
        let saved = state.validated_draft(state.edit.as_ref().unwrap()).unwrap();
        let bytes = serde_json::to_vec(&saved).unwrap();
        state.apply(SavedProfiles::decode(&bytes).unwrap());
        assert_eq!(state.data.fields, data.fields);
        assert_eq!(state.group_name(false), "Work");
        assert_eq!(state.group_name(true), "Public");
        assert_eq!(state.suffix(), "-cheap");
        assert!(SavedProfiles::decode(br#"["partial"]"#).is_err());
    }

    #[test]
    fn blank_metadata_restores_defaults_and_cannot_match_every_id() {
        let mut state = routes("", "");
        state.begin_edit();
        state.update_field(None);
        state.select_profile(1);
        state.update_field(Some("  "));
        state.next_field(true);
        state.update_field(None);
        state.apply(state.validated_draft(state.edit.as_ref().unwrap()).unwrap());
        assert_eq!(state.group_name(false), "Trusted");
        assert_eq!(state.group_name(true), "Untrusted");
        assert_eq!(state.suffix(), DEFAULT_SUFFIX);
        assert!(!state.is_untrusted_model("model-a"));
    }

    #[test]
    fn switching_models_tabs_and_returning_preserves_both_drafts_until_save() {
        let mut state = routes("", "");
        state.begin_edit();
        state.update_field(Some("Draft"));
        state.select_profile(1);
        state.next_field(true);
        state.update_field(Some("-alt"));
        state.catalogs[1] = Catalog::Ready(vec!["a".into(), "b-alt".into()]);
        state.toggle_models();
        assert_eq!(state.options(), ["a-alt", "b-alt", "a"]);
        state.select_profile(0);
        assert!(state.show_models);
        assert_eq!(state.options(), ["model-a"]);
        state.select_profile(1);
        state.choose_model("a-alt");
        assert!(!state.show_models);
        assert_eq!(state.edit.as_ref().unwrap().fields[5], "a-alt");
        assert_eq!(state.edit.as_ref().unwrap().fields[2], "model-a");
        assert_eq!(state.draft.name(0), "Draft");
        state.toggle_models();
        state.toggle_models();
        assert_eq!(state.field, 5);
        state.close_editor();
        state.begin_edit();
        assert_eq!(state.draft.name(0), "Trusted");
        assert_eq!(state.draft.suffix(), DEFAULT_SUFFIX);
        assert!(state.edit.as_ref().unwrap().fields[5].is_empty());
    }

    #[test]
    fn shared_catalog_uses_custom_suffix_once_and_sends_exact_shim_id() {
        let mut state = routes("", "");
        state.groups.suffix = "-alt".into();
        let models = state.merged_models(vec!["a".into(), "b-alt".into()], Some(Ok(vec!["a".into()])));
        assert_eq!(models, ["a", "a-alt", "b-alt"]);
        assert!(!state.is_untrusted_model("a-untrusted"));
        let (provider, key, id) = state.resolve_model("a-alt").unwrap();
        assert_eq!(key.as_deref(), Some("second-key"));
        assert_eq!(id, "a-alt");
        assert_eq!(provider.request(&[], &[])["model"], "a-alt");
    }

    #[test]
    fn separate_catalog_preserves_raw_ids_and_disambiguates_overlaps() {
        let mut state = routes("https://second.test/v1", "custom");
        state.groups.suffix = "-alt".into();
        let models = state.merged_models(
            vec!["model-a".into()],
            Some(Ok(vec!["model-a".into(), "provider/raw".into(), "b-alt".into()])),
        );
        assert_eq!(models, ["model-a", "custom", "model-a-alt", "provider/raw", "b-alt"]);
        for (label, id) in [("model-a-alt", "model-a"), ("provider/raw", "provider/raw"), ("b-alt", "b-alt")] {
            let (provider, key, chosen) = state.resolve_model(label).unwrap();
            assert_eq!(provider.chat_url().host_str(), Some("second.test"));
            assert_eq!(key.as_deref(), Some("second-key"));
            assert_eq!(chosen, id);
            assert_eq!(provider.request(&[], &[])["model"], id);
        }
        assert!(!state.is_untrusted_model("model-a"));
        state.selected.insert("chat".into(), "provider/raw".into());
        state.merged_models(vec!["model-a".into()], Some(Err("offline".into())));
        assert_eq!(state.resolve_session("chat").unwrap().1.as_deref(), Some("second-key"));
    }

    #[test]
    fn last_model_never_routes_another_chat_and_inherited_defaults_keep_their_group() {
        let mut state = routes("", "");
        state.last_model = Some("b-untrusted".into());
        state.selected.insert("picked".into(), "b-untrusted".into());
        assert!(state.untrusted_session("picked"));
        assert!(!state.untrusted_session("unrelated"));
        assert_eq!(state.model_for_session("unrelated").unwrap(), "model-a");
        assert_eq!(state.resolve_session("unrelated").unwrap().1.as_deref(), Some("first-key"));
        assert!(state.untrusted_session("session-public-old"));
        assert_eq!(state.resolve_session("session-public-old").unwrap().1.as_deref(), Some("second-key"));
    }

    #[test]
    fn catalog_refresh_keeps_existing_selections_bound_to_their_original_ids() {
        let mut state = routes("https://second.test/v1", "");
        state.groups.suffix = "-alt".into();
        let models = state.merged_models(
            vec!["x".into(), "first-alt".into()],
            Some(Ok(vec!["x".into(), "x-alt".into()])),
        );
        assert_eq!(models, ["x", "first-alt", "x-alt-alt", "x-alt"]);
        assert!(!state.is_untrusted_model("first-alt"));
        state.selected.insert("old".into(), "x-alt-alt".into());
        state.merged_models(vec!["x".into()], Some(Ok(vec!["x-alt-alt".into()])));
        let (provider, _, model) = state.resolve_session("old").unwrap();
        assert_eq!(provider.chat_url().host_str(), Some("second.test"));
        assert_eq!(model, "x");
    }

    #[test]
    fn changing_an_endpoint_invalidates_catalogs_and_requires_a_new_key() {
        let mut state = routes("", "");
        state.begin_edit();
        state.catalogs = [Catalog::Loading, Catalog::Loading];
        let pending = state.request_ids;
        state.next_field(false);
        state.update_field(Some("https://changed.test/v1"));
        assert_ne!(state.request_ids[0], pending[0]);
        assert_ne!(state.request_ids[1], pending[1]);
        assert!(state.validated_draft(state.edit.as_ref().unwrap()).is_err());
        state.close_editor();
        assert_eq!(state.data.fields[0], "https://first.test/v1");
    }

    #[test]
    fn separate_endpoint_has_its_own_catalog_and_never_inherits_a_key() {
        let mut data = profiles("https://second.test/v1", "custom");
        let catalog = Catalog::Ready(vec!["public-a".into(), "public-b".into()]);
        assert_eq!(model_options(&data, 1, &catalog, DEFAULT_SUFFIX), ["custom", "public-a", "public-b"]);
        assert_eq!(model_options(&data, 1, &Catalog::Loading, DEFAULT_SUFFIX), ["custom"]);
        assert_eq!(catalog_endpoint(&data, 1).1.as_deref(), Some("second-key"));
        data.fields[4].clear();
        assert_eq!(catalog_endpoint(&data, 1).1, None);
        assert_eq!(merged_models(&data, vec!["a".into()], None), ["a"]);
        data.fields[3].clear();
        assert_eq!(catalog_endpoint(&data, 1).1.as_deref(), Some("first-key"));
    }
}
