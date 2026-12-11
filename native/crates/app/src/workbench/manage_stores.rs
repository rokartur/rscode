//! Extensions: Manage Stores... and the Filter > Store searches. Upstream has one gallery and no store UI; the port's
//! design is in port/notes.md "Extension stores". The pick lists every store of `extensions.stores` (checked when
//! enabled), its Remove Store item button drops one, and Add Store... asks a URL, probes which protocol answers it in
//! the background, asks a name and confirms before the store joins the setting.

use exthost::stores::{SETTING, STORE_KEY, StoreKind, Stores};
use gpui::{Context, PromptLevel, Window};
use serde_json::Value;

use super::Workbench;
use crate::commands::Outcome;
use crate::main_thread_quick_open::Owner;
use crate::quick_input::{Button, Entry, Event, Item, Kind, QuickInput, Severity};

pub(crate) const MANAGE_STORES: &str = "workbench.extensions.action.manageStores";
pub(super) const SEARCH_BY_STORE: &str = "extensions.actions.searchByStore.";
const ADD_STORE: &str = "Add Store";

/// The Add Store input box at its step.
#[derive(Clone, Debug, PartialEq)]
pub enum AddStore {
    Url,
    Probing(String),
    Name { kind: StoreKind, url: String },
}

impl Workbench {
    pub(super) fn register_manage_stores_commands(&mut self) {
        self.commands.register(MANAGE_STORES, |workbench, _, window, cx| {
            workbench.show_manage_stores(window, cx);
            Outcome::done()
        });
    }

    /// The Filter > Store command of each store, those of `previous` dropped.
    pub(super) fn register_store_searches(&mut self, previous: &Stores) {
        for store in previous.all() {
            self.commands.unregister(&format!("{SEARCH_BY_STORE}{}", store.name));
        }
        for store in self.stores.all() {
            let filter = crate::extensions_model::store_filter(&store.name);
            self.commands.register(format!("{SEARCH_BY_STORE}{}", store.name), move |workbench, _, window, cx| {
                workbench.search_extensions(&filter, window, cx);
                Outcome::done()
            });
        }
    }

    fn show_manage_stores(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut input = QuickInput::new(0, Kind::QuickPick);
        input.can_select_many = true;
        input.title = Some("Manage Stores".into());
        input.placeholder = Some("Choose the stores to search and install from".into());
        input.custom_label = Some(format!("{ADD_STORE}..."));
        let remove = Button { codicon: Some("close".into()), tooltip: Some("Remove Store".into()), ..Button::default() };
        let items = self.stores.all().iter().enumerate().map(|(handle, store)| Entry::Item(Item { buttons: vec![remove.clone()], description: Some(store.url.clone()), handle: handle as i64, label: store.name.clone(), pickable: true, picked: store.enabled, ..Item::default() }));
        input.set_items(items.collect());
        input.select_picked_items();
        let names = self.stores.all().iter().map(|store| store.name.clone()).collect();
        let id = self.quick_inputs.add(input, Owner::ManageStores(names));
        self.show_quick_input(id, window, cx);
        self.flush_quick_input_events(window, cx);
    }

    pub(crate) fn manage_stores_event(&mut self, id: i64, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Owner::ManageStores(names)) = self.quick_inputs.owner(id) else { return };
        let names = names.clone();
        match event {
            Event::Accept(_) => {
                let selected = self.quick_inputs.get(id).map(QuickInput::selected_handles).unwrap_or_default();
                self.hide_quick_input_by_id(id, window, cx);
                let enabled: Vec<&String> = names.iter().enumerate().filter(|(handle, _)| selected.contains(&(*handle as i64))).map(|(_, name)| name).collect();
                let mut entries = self.store_entries();
                let mut changed = false;
                for entry in &mut entries {
                    let Some(name) = entry["name"].as_str() else { continue };
                    let Some(store) = self.stores.all().iter().find(|store| names.contains(&store.name) && store.name.eq_ignore_ascii_case(name)) else { continue };
                    let on = enabled.iter().any(|enabled| enabled.eq_ignore_ascii_case(name));
                    if on != store.enabled {
                        entry["enabled"] = Value::Bool(on);
                        changed = true;
                    }
                }
                if changed {
                    self.write_stores(entries, cx);
                }
            }
            Event::Custom => {
                self.hide_quick_input_by_id(id, window, cx);
                self.ask_store_url(window, cx);
            }
            Event::TriggerItemButton(handle, _, _) => {
                let Some(name) = names.get(handle as usize).cloned() else { return };
                self.hide_quick_input_by_id(id, window, cx);
                self.remove_store(name, window, cx);
            }
            Event::Hide => self.quick_inputs.remove(id),
            _ => {}
        }
    }

    /// The entries of `extensions.stores` as the settings hold them, those the registry leaves out included.
    fn store_entries(&self) -> Vec<Value> {
        self.setting(SETTING).as_array().cloned().unwrap_or_default()
    }

    fn write_stores(&mut self, entries: Vec<Value>, cx: &mut Context<Self>) {
        let before = self.model_creation_options();
        let written = self.settings.lock().unwrap().update_value(SETTING, Some(&Value::Array(entries)), config::service::Target::User, None, &[]);
        match written {
            Ok(change) => self.configuration_changed(&change, before, cx),
            Err(error) => self.notify_error(error),
        }
    }

    /// Remove Store: the extensions installed from it stay installed and no longer update, which a dialog says
    /// first.
    fn remove_store(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let installed = self.extensions.iter().filter(|extension| extension.description[STORE_KEY].as_str().is_some_and(|store| store.eq_ignore_ascii_case(&name))).count();
        if installed == 0 {
            return self.write_stores_without(&name, cx);
        }
        let detail = match installed {
            1 => "1 extension installed from it stays installed and won't update.".to_owned(),
            count => format!("{count} extensions installed from it stay installed and won't update."),
        };
        let answer = crate::dialog::show_message_box(window, crate::dialog::InTests::Refuse, PromptLevel::Warning, &format!("Remove the store '{name}'?"), Some(&detail), &["Remove Store", "Cancel"], None, cx);
        cx.spawn(async move |workbench, cx| {
            if matches!(answer.await, Ok((0, _))) {
                let _ = workbench.update(cx, |workbench, cx| workbench.write_stores_without(&name, cx));
            }
        })
        .detach();
    }

    fn write_stores_without(&mut self, name: &str, cx: &mut Context<Self>) {
        let entries = self.store_entries().into_iter().filter(|entry| !entry["name"].as_str().is_some_and(|entry| entry.eq_ignore_ascii_case(name)));
        self.write_stores(entries.collect(), cx);
    }

    fn ask_store_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut input = QuickInput::new(0, Kind::InputBox);
        input.title = Some(ADD_STORE.into());
        input.placeholder = Some("https://".into());
        input.prompt = Some("The URL of a VS Code gallery or a Zed extension registry".into());
        let id = self.quick_inputs.add(input, Owner::AddStore(AddStore::Url));
        self.show_quick_input(id, window, cx);
        self.flush_quick_input_events(window, cx);
    }

    pub(crate) fn add_store_event(&mut self, id: i64, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Owner::AddStore(step)) = self.quick_inputs.owner(id) else { return };
        let step = step.clone();
        let value = self.quick_inputs.get(id).map(|input| input.input_box.value.trim().to_owned()).unwrap_or_default();
        match (event, step) {
            (Event::ChangeValue(value), AddStore::Url | AddStore::Probing(_)) => {
                let message = (!value.trim().is_empty()).then(|| store_url_error(&self.stores, value.trim())).flatten();
                self.set_add_store_step(id, AddStore::Url, message);
            }
            (Event::ChangeValue(value), AddStore::Name { kind, url }) => {
                let message = store_name_error(&self.stores, value.trim());
                self.set_add_store_step(id, AddStore::Name { kind, url }, message);
            }
            (Event::Accept(_), AddStore::Url) if !value.is_empty() && store_url_error(&self.stores, &value).is_none() => {
                let url = value.trim_end_matches('/').to_owned();
                self.set_add_store_step(id, AddStore::Probing(url.clone()), None);
                self.probe_store(id, url, window, cx);
            }
            (Event::Accept(_), AddStore::Name { kind, url }) if store_name_error(&self.stores, &value).is_none() => {
                self.hide_quick_input_by_id(id, window, cx);
                self.confirm_store(exthost::stores::Store { enabled: true, kind, name: value, url }, window, cx);
            }
            (Event::Hide, _) => self.quick_inputs.remove(id),
            _ => return,
        }
        self.flush_quick_input_events(window, cx);
    }

    fn set_add_store_step(&mut self, id: i64, step: AddStore, message: Option<String>) {
        if let Some(input) = self.quick_inputs.get_mut(id) {
            input.busy = matches!(step, AddStore::Probing(_));
            input.severity = if message.is_some() { Severity::Error } else { Severity::Ignore };
            input.validation_message = message;
        }
        if let Some(Owner::AddStore(current)) = self.quick_inputs.owner_mut(id) {
            *current = step;
        }
    }

    /// The probe runs in the background; a URL typed meanwhile drops its answer.
    fn probe_store(&mut self, id: i64, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let probe = {
            let url = url.clone();
            cx.background_executor().spawn(async move { Stores::probe(&url, &crate::VERSION) })
        };
        cx.spawn_in(window, async move |workbench, cx| {
            let kind = probe.await;
            let _ = workbench.update_in(cx, |workbench, window, cx| {
                if !matches!(workbench.quick_inputs.owner(id), Some(Owner::AddStore(AddStore::Probing(probing))) if *probing == url) {
                    return;
                }
                match kind {
                    Some(kind) => {
                        let name = unique_store_name(&workbench.stores, &url);
                        workbench.set_add_store_step(id, AddStore::Name { kind, url }, None);
                        if let Some(input) = workbench.quick_inputs.get_mut(id) {
                            input.prompt = Some("The name the Extensions view shows for the store".into());
                            input.placeholder = None;
                            input.set_value(name);
                        }
                    }
                    None => workbench.set_add_store_step(id, AddStore::Url, Some("No extension store answers at this URL.".into())),
                }
                workbench.flush_quick_input_events(window, cx);
            });
        })
        .detach();
    }

    fn confirm_store(&mut self, store: exthost::stores::Store, window: &mut Window, cx: &mut Context<Self>) {
        let message = format!("Extensions from '{}' run with your user rights. Only add stores you trust.", store.name);
        let answer = crate::dialog::show_message_box(window, crate::dialog::InTests::Refuse, PromptLevel::Warning, &message, None, &[ADD_STORE, "Cancel"], None, cx);
        cx.spawn(async move |workbench, cx| {
            if matches!(answer.await, Ok((0, _))) {
                let _ = workbench.update(cx, |workbench, cx| {
                    let mut entries = workbench.store_entries();
                    entries.push(store.to_value());
                    workbench.write_stores(entries, cx);
                });
            }
        })
        .detach();
    }
}

/// The host of an `https` URL; None for any other URL.
fn https_host(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok().filter(|parsed| parsed.scheme() == "https")?;
    parsed.host_str().filter(|host| !host.is_empty()).map(str::to_owned)
}

fn store_url_error(stores: &Stores, url: &str) -> Option<String> {
    if https_host(url).is_none() {
        return Some("Type an https URL.".into());
    }
    let url = url.trim_end_matches('/');
    stores.all().iter().find(|store| store.url.trim_end_matches('/').eq_ignore_ascii_case(url)).map(|store| format!("The store '{}' has this URL.", store.name))
}

fn store_name_error(stores: &Stores, name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("Type a name for the store.".into());
    }
    stores.get(name).map(|store| format!("A store named '{}' exists.", store.name))
}

/// The URL's host, numbered when a store has that name.
fn unique_store_name(stores: &Stores, url: &str) -> String {
    let host = url::Url::parse(url).ok().and_then(|parsed| parsed.host_str().map(str::to_owned)).unwrap_or_default();
    std::iter::once(host.clone()).chain((2..).map(|number| format!("{host} ({number})"))).find(|name| stores.get(name).is_none()).expect("an unused name")
}

#[cfg(test)]
mod tests;
