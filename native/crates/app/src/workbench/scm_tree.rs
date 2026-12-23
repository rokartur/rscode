//! scmViewPane.ts view modes: the list sorted by `SCMTreeSorter` (path, name or status), and the tree of
//! `ResourceTree` folders, compressed with `scm.compactFolders`, folders before files. The mode is `scm.viewMode` in
//! workspace storage, `scm.defaultViewMode` when unset.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{Bounds, ClickEvent, Context, Div, MouseButton, MouseDownEvent, Stateful, div, prelude::*, px};
use serde_json::{Value, json};

use super::Workbench;
use super::scm_view::{INDENT, ROW_HEIGHT, TWISTIE};
use crate::commands::Outcome;
use crate::explorer::compare_file_names;
use crate::file_icons::FolderIcon;
use crate::menus::MenuId;
use crate::scm::{Group, Provider, Resource};
use crate::search_model::compare_paths;

const VIEW_MODE_KEY: &str = "scm.viewMode";
const VIEW_SORT_KEY: &str = "scm.viewSortKey";

/// One row below a group: a folder (path relative to the root, its label with compressed parents joined by `/`) or a
/// resource, with its tree depth.
#[derive(Clone, Debug, PartialEq)]
pub enum TreeRow {
    Folder { path: PathBuf, label: String, depth: usize },
    Resource { index: usize, depth: usize },
}

/// The view mode settings that shape a group's rows, read once per frame in `scm_changes_pane`.
pub(super) struct ScmViewMode {
    pub(super) tree: bool,
    pub(super) sort_key: String,
    pub(super) compact: bool,
}

impl Workbench {
    pub(super) fn register_scm_view_mode_commands(&mut self) {
        for (ids, mode) in [(["workbench.scm.action.setListViewMode", "workbench.scm.action.setListViewModeNavigation"], "list"), (["workbench.scm.action.setTreeViewMode", "workbench.scm.action.setTreeViewModeNavigation"], "tree")] {
            for id in ids {
                self.commands.register(id, move |workbench, _, _, cx| {
                    workbench.workspace_storage.lock().unwrap().set(VIEW_MODE_KEY, mode.to_string());
                    cx.notify();
                    Outcome::done()
                });
            }
        }
        for (id, key) in [("workbench.scm.action.setSortKey.name", "name"), ("workbench.scm.action.setSortKey.path", "path"), ("workbench.scm.action.setSortKey.status", "status")] {
            self.commands.register(id, move |workbench, _, _, cx| {
                workbench.workspace_storage.lock().unwrap().set(VIEW_SORT_KEY, key.to_string());
                cx.notify();
                Outcome::done()
            });
        }
    }

    /// `ResourceRenderer` of a folder node: twistie, folder icon, the compressed label and `MenuId.SCMResourceFolderContext`
    /// inline on hover and as its context menu, run with the folder's resources (`RepositoryPaneActionRunner`).
    #[allow(clippy::too_many_arguments, reason = "provider, group, folder path and label, depth, tree indent and menu context")]
    pub(super) fn scm_folder_row(&self, provider: &Provider, group: &Group, path: PathBuf, label: String, depth: usize, tree_indent: f32, context: Rc<crate::contextkey::KeyContext>, cx: &mut Context<Self>) -> Stateful<Div> {
        let foreground = self.foreground_or("sideBar.foreground");
        let key = (provider.handle, group.handle, path);
        let expanded = !self.scm.collapsed_folders.contains(&key);
        let icon = self.file_icons.as_ref().and_then(|icons| icons.folder_icon(FolderIcon { path: Path::new(&label), is_root: false, expanded }, self.theme.kind, 13., ROW_HEIGHT, foreground));
        let label_margin = if icon.is_some() { 6. } else { 3. };
        let id = gpui::SharedString::from(folder_row_id(provider.handle, group.handle, &key.2));
        let (scheme, root) = super::host_requests::uri_parts(&provider.root_uri).unwrap_or_default();
        let paths: Vec<PathBuf> = group.resources.iter().map(resource_path).collect();
        let folder = root.join(&key.2);
        let ignore_case = scm_ignore_case(scheme, group);
        let args: Vec<Value> = folder_resources(&folder, &paths, ignore_case).into_iter().map(|index| Self::resource_arg(provider, group, &group.resources[index])).collect();
        // renderCompressedElements: `fileDecorations: { colors: false, badges: true }`; labels.ts titles the label with
        // its path, then the decoration's tooltip.
        let decoration = self.file_decoration(&folder, true);
        let badge = self.decoration_badge(decoration.as_ref(), foreground);
        let title = match decoration.as_ref().and_then(|decoration| decoration.tooltip.as_deref()) {
            Some(tooltip) => format!("{} \u{2022} {tooltip}", crate::quick_input::path_label(&folder, None)),
            None => crate::quick_input::path_label(&folder, None),
        };
        let hover = self.hover_target(gpui::SharedString::from(format!("{id}-hover")), super::hover::HoverContent::Text(title), super::hover::HoverOptions::mouse());
        let actions = self.inline_actions(MenuId::ScmResourceFolderContext, None, &context, args.clone(), foreground, cx);
        let selector = id.to_string();
        div()
            .id(id.clone())
            .debug_selector(move || selector)
            .group(id.clone())
            .h(px(ROW_HEIGHT))
            .relative()
            // A group's children: one tree level (`tree_indent`) further in than the group row's twistie.
            .pl(px(INDENT + (1 + depth) as f32 * tree_indent + 3.))
            .pr(px(8.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|row| row.bg(self.color("list.hoverBackground")))
            .on_click(cx.listener(move |workbench, _: &ClickEvent, _, cx| {
                if !workbench.scm.collapsed_folders.remove(&key) {
                    workbench.scm.collapsed_folders.insert(key.clone());
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |workbench, event: &MouseDownEvent, window, cx| {
                let actions = crate::menus::menu_group_actions(&workbench.menus, MenuId::ScmResourceFolderContext, &*context, |group| group != "inline");
                workbench.show_context_menu_actions(actions, &context, Bounds::new(event.position, Default::default()), args.clone(), window, cx);
            }))
            .child(hover)
            .child(self.icon(if expanded { "chevron-down" } else { "chevron-right" }, TWISTIE, 16., foreground))
            // explorerViewer.ts as the Explorer: a theme without folder icons (Seti) puts the label right after the twistie.
            .children(icon.map(|icon| {
                let icon_selector = format!("{id}-icon");
                icon.debug_selector(move || icon_selector).ml(px(3.))
            }))
            .child(div().flex_1().min_w_0().ml(px(label_margin)).truncate().child(label))
            .child(div().flex_shrink_0().invisible().group_hover(id, |actions| actions.visible()).child(actions))
            .children(badge)
    }

    pub(super) fn scm_tree_mode(&self) -> bool {
        let stored = self.workspace_storage.lock().unwrap().get(VIEW_MODE_KEY).map(str::to_string);
        stored.map_or(self.setting("scm.defaultViewMode") == json!("tree"), |mode| mode == "tree")
    }

    /// `scm.viewSortKey` in workspace storage, `scm.defaultViewSortKey` when unset.
    fn scm_sort_key(&self) -> String {
        let stored = self.workspace_storage.lock().unwrap().get(VIEW_SORT_KEY).map(str::to_string);
        stored.unwrap_or_else(|| self.setting("scm.defaultViewSortKey").as_str().unwrap_or("path").to_string())
    }

    /// The view mode settings read once per frame so per-group row lookups do not re-lock storage and settings.
    pub(super) fn scm_view_mode(&self) -> ScmViewMode {
        let tree = self.scm_tree_mode();
        // The sort key orders the list only, and the root and the compaction shape the tree only.
        let sort_key = if tree { String::new() } else { self.scm_sort_key() };
        let compact = tree && self.setting("scm.compactFolders") != json!(false);
        ScmViewMode { tree, sort_key, compact }
    }

    /// The rows of one group's resources in `mode`, every folder expanded; `visible_rows` hides what the
    /// collapsed folders cover. Built once for each state of the resources and of the settings the rows come from, not
    /// in every frame: sorting or building the tree of every resource costs time in proportion to the group, while a
    /// frame draws the few dozen rows in view.
    pub(super) fn scm_rows(&self, provider: u64, group: &Group, scheme: &str, root: &Path, mode: &ScmViewMode) -> Rc<Vec<TreeRow>> {
        let ignore_case = scm_ignore_case(scheme, group);
        let key = RowsKey { revision: group.revision, tree: mode.tree, sort_key: &mode.sort_key, compact: mode.compact, ignore_case, root: if mode.tree { root } else { Path::new("") } };
        self.scm.row_cache.borrow_mut().rows((provider, group.handle), &key, || {
            if !mode.tree {
                return list_rows(&group.resources, &mode.sort_key);
            }
            let paths: Vec<PathBuf> = group.resources.iter().map(resource_path).collect();
            tree_rows_with_case(root, &paths, mode.compact, ignore_case, &|_| false)
        })
    }
}

fn scm_ignore_case(scheme: &str, group: &Group) -> bool {
    cfg!(windows) && (scheme == "file" || (scheme.is_empty() && group.resources.first().is_some_and(|resource| resource.uri["scheme"] == json!("file"))))
}

/// What the rows of a group come from: they stay as built while all of it is the same.
struct RowsKey<'a> {
    revision: u64,
    tree: bool,
    sort_key: &'a str,
    compact: bool,
    ignore_case: bool,
    root: &'a Path,
}

struct CachedRows {
    revision: u64,
    tree: bool,
    sort_key: String,
    compact: bool,
    ignore_case: bool,
    root: PathBuf,
    rows: Rc<Vec<TreeRow>>,
}

impl CachedRows {
    fn matches(&self, key: &RowsKey) -> bool {
        let same_root = if key.ignore_case { files::paths_equal(&self.root, key.root) } else { self.root == key.root };
        (self.revision, self.tree, self.compact, self.ignore_case) == (key.revision, key.tree, key.compact, key.ignore_case) && self.sort_key == key.sort_key && same_root
    }
}

/// The rows of each group as `ScmView` last built them, by provider and group handle.
#[derive(Default)]
pub struct RowCache {
    groups: HashMap<(u64, u64), CachedRows>,
}

impl RowCache {
    /// The rows cached for `group` when they come from `key`, else what `build` returns, which is then cached.
    fn rows(&mut self, group: (u64, u64), key: &RowsKey, build: impl FnOnce() -> Vec<TreeRow>) -> Rc<Vec<TreeRow>> {
        if let Some(cached) = self.groups.get(&group).filter(|cached| cached.matches(key)) {
            return cached.rows.clone();
        }
        let rows = Rc::new(build());
        let cached = CachedRows {
            revision: key.revision,
            tree: key.tree,
            sort_key: key.sort_key.to_string(),
            compact: key.compact,
            ignore_case: key.ignore_case,
            root: key.root.to_path_buf(),
            rows: rows.clone(),
        };
        self.groups.insert(group, cached);
        rows
    }

    /// Drops the rows of the groups `shown` rejects, so those of an unregistered or hidden repository do not stay.
    pub(super) fn retain(&mut self, shown: impl Fn(u64, u64) -> bool) {
        self.groups.retain(|(provider, group), _| shown(*provider, *group));
    }
}

/// The rows of a fully expanded `rows` that show when the folders `collapsed` is true for hide their children: the
/// deeper rows that follow such a folder. The same rows as `tree_rows` builds with the folders collapsed.
pub fn visible_rows<'a>(rows: &'a [TreeRow], collapsed: &'a dyn Fn(&Path) -> bool) -> impl Iterator<Item = &'a TreeRow> {
    let mut hidden_below: Option<usize> = None;
    rows.iter().filter(move |row| {
        let (TreeRow::Folder { depth, .. } | TreeRow::Resource { depth, .. }) = row;
        if let Some(folder_depth) = hidden_below {
            if *depth > folder_depth {
                return false;
            }
            hidden_below = None;
        }
        if let TreeRow::Folder { path, .. } = row
            && collapsed(path)
        {
            hidden_below = Some(*depth);
        }
        true
    })
}

fn folder_row_id(provider_handle: u64, group_handle: u64, path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        format!("scm-folder-{provider_handle}-{group_handle}-{}", text.replace('\\', "/"))
    } else {
        format!("scm-folder-{provider_handle}-{group_handle}-{text}")
    }
}

fn resource_path(resource: &Resource) -> PathBuf {
    super::host_requests::uri_parts(&resource.uri).map(|(_, path)| path).unwrap_or_default()
}

/// `ResourceTree.collect` of the folder at `folder`: its resources depth first, each node's children in the order
/// they were added. `ignore_case` follows the provider's casing rule (true only for local `file:` paths on Windows).
pub fn folder_resources(folder: &Path, paths: &[PathBuf], ignore_case: bool) -> Vec<usize> {
    let inside: Vec<(usize, Vec<String>)> = paths
        .iter()
        .enumerate()
        .filter_map(|(index, path)| {
            let relative = if ignore_case {
                files::strip_prefix_platform(path, folder)
            } else {
                path.strip_prefix(folder).ok().map(Path::to_path_buf)
            };
            relative.map(|relative| (index, relative.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect()))
        })
        .collect();
    // A resource at the folder's own path is the node's element, collected before its children.
    let mut resources: Vec<usize> = inside.iter().filter(|(_, parts)| parts.is_empty()).map(|(index, _)| *index).collect();
    collect(&inside.iter().filter(|(_, parts)| !parts.is_empty()).map(|(index, parts)| (*index, parts.as_slice())).collect::<Vec<_>>(), ignore_case, &mut resources);
    resources
}

fn component_names_eq(a: &str, b: &str, ignore_case: bool) -> bool {
    if ignore_case { a.eq_ignore_ascii_case(b) } else { a == b }
}

fn collect(nodes: &[(usize, &[String])], ignore_case: bool, resources: &mut Vec<usize>) {
    let mut names: Vec<&String> = Vec::new();
    for (_, parts) in nodes {
        if !names.iter().any(|name| component_names_eq(name, &parts[0], ignore_case)) {
            names.push(&parts[0]);
        }
    }
    for name in names {
        let mut deeper = Vec::new();
        for (index, parts) in nodes.iter().filter(|(_, parts)| component_names_eq(&parts[0], name, ignore_case)) {
            match parts.len() {
                1 => resources.push(*index),
                _ => deeper.push((*index, &parts[1..])),
            }
        }
        collect(&deeper, ignore_case, resources);
    }
}

/// `SCMTreeSorter` in list mode.
pub fn list_rows(resources: &[Resource], sort_key: &str) -> Vec<TreeRow> {
    let paths: Vec<PathBuf> = resources.iter().map(resource_path).collect();
    let mut order: Vec<usize> = (0..resources.len()).collect();
    order.sort_by(|&a, &b| {
        let name = |index: usize| paths[index].file_name().unwrap_or_default().to_string_lossy();
        if sort_key == "name" {
            return compare_file_names(&name(a), &name(b));
        }
        if sort_key == "status" && resources[a].tooltip != resources[b].tooltip {
            return resources[a].tooltip.cmp(&resources[b].tooltip);
        }
        compare_paths(&paths[a].to_string_lossy(), &paths[b].to_string_lossy())
    });
    order.into_iter().map(|index| TreeRow::Resource { index, depth: 0 }).collect()
}

/// A `ResourceTree` folder: its child folders by name and its resources.
#[derive(Default)]
struct Folder {
    folders: Vec<(String, Folder)>,
    resources: Vec<usize>,
}

/// `ResourceTree` of the resources at `paths` under `root`, then the rows of a compressible tree, folders first by name.
pub fn tree_rows(root: &Path, paths: &[PathBuf], compact: bool, collapsed: &dyn Fn(&Path) -> bool) -> Vec<TreeRow> {
    tree_rows_with_case(root, paths, compact, cfg!(windows), collapsed)
}

/// `ResourceTree` of the resources at `paths` under `root` using `ignore_case` (matching `folder_resources`).
pub fn tree_rows_with_case(root: &Path, paths: &[PathBuf], compact: bool, ignore_case: bool, collapsed: &dyn Fn(&Path) -> bool) -> Vec<TreeRow> {
    let mut top = Folder::default();
    for (index, path) in paths.iter().enumerate() {
        let mut folder = &mut top;
        for part in tree_folder_parts(path, root, ignore_case) {
            let position = match folder.folders.iter().position(|(name, _)| component_names_eq(name, &part, ignore_case)) {
                Some(position) => position,
                None => {
                    folder.folders.push((part, Folder::default()));
                    folder.folders.len() - 1
                }
            };
            folder = &mut folder.folders[position].1;
        }
        folder.resources.push(index);
    }
    let mut rows = Vec::new();
    push_children(&top, PathBuf::new(), 0, paths, compact, collapsed, &mut rows);
    rows
}

fn tree_folder_parts(path: &Path, root: &Path, ignore_case: bool) -> Vec<String> {
    let relative = if ignore_case {
        files::strip_prefix_platform(path, root)
    } else {
        path.strip_prefix(root).ok().map(Path::to_path_buf)
    };
    // A rootless provider (`root_uri = null`) passes an empty root, so prefix stripping succeeds with an
    // absolute or rooted remainder; route those through the prefix-preserving fallback below.
    if let Some(relative) = relative
        && !relative.is_absolute()
        && !relative.has_root()
        && !matches!(relative.components().next(), Some(std::path::Component::Prefix(_)))
    {
        return relative
            .parent()
            .into_iter()
            .flat_map(Path::components)
            .filter_map(|part| match part {
                std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
    }
    // Outside `root` (including a case-sensitive mismatch or rootless provider): attach any leading prefix/root
    // to the first folder name instead of creating a fake `/` folder row, while keeping `root.join(folder_path)`
    // equal to the resource's folder.
    let path = if ignore_case { files::strip_verbatim_prefix(path) } else { path };
    let Some(parent) = path.parent() else { return Vec::new() };
    let mut leading = String::new();
    let mut has_prefix = false;
    let mut parts = Vec::new();
    for component in parent.components() {
        match component {
            std::path::Component::Prefix(prefix) => {
                has_prefix = true;
                leading.push_str(&prefix.as_os_str().to_string_lossy());
            }
            std::path::Component::RootDir => {
                if has_prefix {
                    leading.push_str(&component.as_os_str().to_string_lossy());
                } else {
                    leading.push('/');
                }
            }
            std::path::Component::Normal(name) => {
                let name = name.to_string_lossy();
                if leading.is_empty() {
                    parts.push(name.into_owned());
                } else {
                    leading.push_str(&name);
                    parts.push(std::mem::take(&mut leading));
                }
            }
            std::path::Component::CurDir | std::path::Component::ParentDir => {}
        }
    }
    parts
}

fn push_children(folder: &Folder, path: PathBuf, depth: usize, paths: &[PathBuf], compact: bool, collapsed: &dyn Fn(&Path) -> bool, rows: &mut Vec<TreeRow>) {
    let mut folders: Vec<&(String, Folder)> = folder.folders.iter().collect();
    folders.sort_by(|a, b| compare_file_names(&a.0, &b.0));
    for (name, child) in folders {
        let mut label = name.clone();
        let mut child_path = path.join(name);
        let mut node = child;
        // compressedObjectTreeModel.ts: a folder whose only child is a folder joins it.
        while compact && node.resources.is_empty() && node.folders.len() == 1 {
            let (next_name, next) = &node.folders[0];
            label = format!("{label}/{next_name}");
            child_path = child_path.join(next_name);
            node = next;
        }
        rows.push(TreeRow::Folder { path: child_path.clone(), label, depth });
        if !collapsed(&child_path) {
            push_children(node, child_path, depth + 1, paths, compact, collapsed, rows);
        }
    }
    let mut files = folder.resources.clone();
    files.sort_by(|&a, &b| {
        let name = |index: usize| paths[index].file_name().unwrap_or_default().to_string_lossy().into_owned();
        compare_file_names(&name(a), &name(b))
    });
    rows.extend(files.into_iter().map(|index| TreeRow::Resource { index, depth }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resources(paths: &[&str]) -> Vec<Resource> {
        paths.iter().map(|path| Resource { uri: json!({ "scheme": "file", "path": format!("/r/{path}") }), ..Resource::default() }).collect()
    }

    #[test]
    fn the_tree_puts_folders_first_and_compresses_single_folders() {
        let resources = resources(&["b.txt", "src/deep/x.ts", "a.txt", "lib/one.ts", "lib/sub/two.ts"]);
        let paths: Vec<PathBuf> = resources.iter().map(resource_path).collect();
        let rows = tree_rows(Path::new("/r"), &paths, true, &|_| false);
        assert_eq!(
            rows,
            vec![
                TreeRow::Folder { path: "lib".into(), label: "lib".into(), depth: 0 },
                TreeRow::Folder { path: "lib/sub".into(), label: "sub".into(), depth: 1 },
                TreeRow::Resource { index: 4, depth: 2 },
                TreeRow::Resource { index: 3, depth: 1 },
                TreeRow::Folder { path: "src/deep".into(), label: "src/deep".into(), depth: 0 },
                TreeRow::Resource { index: 1, depth: 1 },
                TreeRow::Resource { index: 2, depth: 0 },
                TreeRow::Resource { index: 0, depth: 0 },
            ]
        );
        let collapsed = tree_rows(Path::new("/r"), &paths, true, &|path| path == Path::new("lib"));
        assert_eq!(collapsed.len(), 5);
    }

    /// resourceTree.test.ts: deleting a child does not remove a folder that has its own element.
    #[test]
    fn deleting_the_last_child_keeps_the_parent_resource() {
        let paths: Vec<_> = resources(&["a/foo", "a/foo/x/file.txt", "b/bar.txt"]).iter().map(resource_path).collect();
        let rows = |paths: &[PathBuf]| tree_rows(Path::new("/r"), paths, false, &|_| false);
        assert!(rows(&paths).contains(&TreeRow::Resource { index: 1, depth: 3 }));
        assert_eq!(rows(&paths[..1]), [TreeRow::Folder { path: "a".into(), label: "a".into(), depth: 0 }, TreeRow::Resource { index: 0, depth: 1 }]);
    }

    /// A folder row's actions get `ResourceTree.collect` of its node: depth first in insertion order.
    #[test]
    fn a_folder_collects_its_resources_depth_first() {
        let resources = resources(&["src/b.ts", "src/deep/x.ts", "lib/one.ts", "src/a.ts", "src/deep/y.ts"]);
        let paths: Vec<PathBuf> = resources.iter().map(resource_path).collect();
        assert_eq!(folder_resources(Path::new("/r/src"), &paths, cfg!(windows)), [0, 1, 4, 3]);
        assert_eq!(folder_resources(Path::new("/r/src/deep"), &paths, cfg!(windows)), [1, 4]);
    }

    #[test]
    fn folder_resources_preserves_case_for_virtual_providers() {
        let paths = vec![PathBuf::from("/w/A/x.ts"), PathBuf::from("/w/a/y.ts")];
        assert_eq!(folder_resources(Path::new("/w/A"), &paths, false), [0]);
        assert_eq!(folder_resources(Path::new("/w/a"), &paths, false), [1]);
    }

    #[cfg(not(windows))]
    #[test]
    fn folder_row_id_preserves_posix_backslashes_with_compact_folders() {
        let resources = resources(&[r"a\b/x.ts", "a/b/y.ts"]);
        let paths: Vec<PathBuf> = resources.iter().map(resource_path).collect();
        let rows = tree_rows(Path::new("/r"), &paths, true, &|_| false);
        let folder_ids: Vec<String> = rows
            .iter()
            .filter_map(|row| match row {
                TreeRow::Folder { path, .. } => Some(folder_row_id(0, 1, path)),
                TreeRow::Resource { .. } => None,
            })
            .collect();
        assert_eq!(folder_ids.len(), 2);
        assert_ne!(folder_ids[0], folder_ids[1]);
        assert!(folder_ids.contains(&r"scm-folder-0-1-a\b".to_string()));
        assert!(folder_ids.contains(&"scm-folder-0-1-a/b".to_string()));
    }

    #[test]
    fn the_list_sorts_by_path_then_by_name() {
        let resources = resources(&["z/a.txt", "b.txt", "a/c.txt"]);
        let order = |rows: Vec<TreeRow>| rows.into_iter().map(|row| match row { TreeRow::Resource { index, .. } => index, TreeRow::Folder { .. } => usize::MAX }).collect::<Vec<_>>();
        assert_eq!(order(list_rows(&resources, "path")), [1, 2, 0]);
        assert_eq!(order(list_rows(&resources, "name")), [0, 1, 2]);
    }

    /// Every set of collapsed folders, each with and without compaction: hiding the rows under them in the fully
    /// expanded rows is `tree_rows` with those folders collapsed.
    #[test]
    fn collapsing_folders_hides_the_rows_under_them_as_the_tree_does() {
        let resources = resources(&["b.txt", "src/deep/x.ts", "src/deep/y.ts", "a.txt", "lib/one.ts", "lib/sub/two.ts", "lib/sub/more/three.ts", "lib/sub/more/four.ts", "lib/z.ts"]);
        let paths: Vec<PathBuf> = resources.iter().map(resource_path).collect();
        for compact in [true, false] {
            let expanded = tree_rows(Path::new("/r"), &paths, compact, &|_| false);
            let folders: Vec<PathBuf> = expanded.iter().filter_map(|row| if let TreeRow::Folder { path, .. } = row { Some(path.clone()) } else { None }).collect();
            assert!(folders.len() >= 4, "the fixture has nested folders: {folders:?}");
            // Each of the 2^n sets of collapsed folders.
            for set in 0..1u32 << folders.len() {
                let collapsed = |path: &Path| folders.iter().position(|folder| folder == path).is_some_and(|bit| set >> bit & 1 == 1);
                let hidden: Vec<TreeRow> = visible_rows(&expanded, &collapsed).cloned().collect();
                assert_eq!(hidden, tree_rows(Path::new("/r"), &paths, compact, &collapsed), "compact {compact}, collapsed set {set:b}");
            }
        }
    }

    #[test]
    fn the_list_shows_every_row_whatever_is_collapsed() {
        let resources = resources(&["z/a.txt", "b.txt"]);
        let rows = list_rows(&resources, "path");
        assert_eq!(visible_rows(&rows, &|_| true).count(), 2);
    }

    fn rows_key<'a>(revision: u64, tree: bool, sort_key: &'a str, root: &'a Path) -> RowsKey<'a> {
        RowsKey { revision, tree, sort_key, compact: true, ignore_case: cfg!(windows), root }
    }

    #[test]
    fn the_rows_are_built_again_only_when_what_they_come_from_changes() {
        let mut cache = RowCache::default();
        let builds = std::cell::Cell::new(0);
        let rows = |cache: &mut RowCache, group, key: &RowsKey| {
            cache.rows(group, key, || {
                builds.set(builds.get() + 1);
                vec![TreeRow::Resource { index: builds.get(), depth: 0 }]
            })
        };
        let root = Path::new("/r");
        let first = rows(&mut cache, (1, 1), &rows_key(1, false, "path", root));
        assert_eq!(builds.get(), 1);
        // The same state, as in every frame that follows.
        for _ in 0..100 {
            assert!(Rc::ptr_eq(&first, &rows(&mut cache, (1, 1), &rows_key(1, false, "path", root))));
        }
        assert_eq!(builds.get(), 1);
        // Another group has its own rows.
        rows(&mut cache, (1, 2), &rows_key(1, false, "path", root));
        assert_eq!(builds.get(), 2);
        // Resources that changed, the sort key, the view mode and the root each build them again.
        rows(&mut cache, (1, 1), &rows_key(2, false, "path", root));
        rows(&mut cache, (1, 1), &rows_key(2, false, "name", root));
        rows(&mut cache, (1, 1), &rows_key(2, true, "", root));
        rows(&mut cache, (1, 1), &rows_key(2, true, "", Path::new("/other")));
        assert_eq!(builds.get(), 6);
        // A group that is no longer shown is dropped, and built again when it shows.
        cache.retain(|_, group| group == 1);
        rows(&mut cache, (1, 2), &rows_key(1, false, "path", root));
        assert_eq!(builds.get(), 7);
    }

    #[cfg(windows)]
    #[test]
    fn tree_and_folder_resources_match_windows_case_and_verbatim_paths() {
        let paths = vec![PathBuf::from(r"\\?\c:\repo\src\a.ts"), PathBuf::from(r"C:\Repo\src\b.ts")];
        let rows = tree_rows_with_case(Path::new(r"C:\repo"), &paths, false, true, &|_| false);
        assert_eq!(
            rows,
            vec![
                TreeRow::Folder { path: "src".into(), label: "src".into(), depth: 0 },
                TreeRow::Resource { index: 0, depth: 1 },
                TreeRow::Resource { index: 1, depth: 1 },
            ]
        );
        assert_eq!(folder_resources(Path::new(r"C:\REPO\SRC"), &paths, true), [0, 1]);
        assert_eq!(folder_row_id(0, 1, Path::new(r"src\nested")), "scm-folder-0-1-src/nested");
    }

    #[cfg(windows)]
    #[test]
    fn virtual_provider_tree_and_folder_resources_preserve_case_without_fake_root_folder() {
        let root = Path::new("/Repo");
        let paths = vec![PathBuf::from("/repo/src/a.ts")];
        let group = Group {
            handle: 1,
            id: "workingTree".into(),
            label: "Changes".into(),
            hide_when_empty: false,
            context_value: None,
            resources: vec![Resource {
                handle: 1,
                uri: json!({ "scheme": "memfs", "path": "/repo/src/a.ts" }),
                icons: [Value::Null, Value::Null],
                tooltip: String::new(),
                strike_through: false,
                faded: false,
                context_value: None,
                command: None,
                multi_diff_original: None,
                multi_diff_modified: None,
            }],
            revision: 1,
        };
        assert!(!scm_ignore_case("memfs", &group));
        assert!(scm_ignore_case("file", &group));

        let compact = tree_rows_with_case(root, &paths, true, false, &|_| false);
        assert_eq!(
            compact,
            vec![
                TreeRow::Folder { path: PathBuf::from("/repo").join("src"), label: "/repo/src".into(), depth: 0 },
                TreeRow::Resource { index: 0, depth: 1 },
            ]
        );
        for row in &compact {
            if let TreeRow::Folder { path, .. } = row {
                assert_eq!(folder_resources(&root.join(path), &paths, false), [0]);
            }
        }

        let expanded = tree_rows_with_case(root, &paths, false, false, &|_| false);
        assert_eq!(
            expanded,
            vec![
                TreeRow::Folder { path: PathBuf::from("/repo"), label: "/repo".into(), depth: 0 },
                TreeRow::Folder { path: PathBuf::from("/repo").join("src"), label: "src".into(), depth: 1 },
                TreeRow::Resource { index: 0, depth: 2 },
            ]
        );
        assert!(!expanded.iter().any(|row| matches!(row, TreeRow::Folder { label, .. } if label == "/" || label == r"\")));
        for row in &expanded {
            if let TreeRow::Folder { path, .. } = row {
                assert_eq!(folder_resources(&root.join(path), &paths, false), [0]);
            }
        }

        // Local file: providers on Windows still fold case when building and collecting folders.
        let local = tree_rows_with_case(root, &paths, true, true, &|_| false);
        assert_eq!(
            local,
            vec![
                TreeRow::Folder { path: "src".into(), label: "src".into(), depth: 0 },
                TreeRow::Resource { index: 0, depth: 1 },
            ]
        );
        assert_eq!(folder_resources(&root.join("src"), &paths, true), [0]);
    }

    fn displayed_subtree_resources(rows: &[TreeRow], folder_index: usize) -> Vec<usize> {
        let TreeRow::Folder { depth: folder_depth, .. } = rows[folder_index] else { return Vec::new() };
        let mut resources = Vec::new();
        for row in &rows[folder_index + 1..] {
            match *row {
                TreeRow::Folder { depth, .. } if depth <= folder_depth => break,
                TreeRow::Resource { depth, .. } if depth <= folder_depth => break,
                TreeRow::Resource { index, .. } => resources.push(index),
                TreeRow::Folder { .. } => {}
            }
        }
        resources
    }

    #[test]
    fn folder_grouping_matches_folder_resources_for_local_and_virtual_providers() {
        // Virtual providers (ignore_case = false) keep Src and src as separate subtrees.
        let virtual_root = Path::new("/repo");
        let virtual_paths = vec![PathBuf::from("/repo/Src/a.ts"), PathBuf::from("/repo/src/b.ts")];
        let virtual_rows = tree_rows_with_case(virtual_root, &virtual_paths, false, false, &|_| false);
        let virtual_folders: Vec<(usize, &PathBuf)> = virtual_rows
            .iter()
            .enumerate()
            .filter_map(|(idx, row)| match row {
                TreeRow::Folder { path, .. } => Some((idx, path)),
                TreeRow::Resource { .. } => None,
            })
            .collect();
        assert_eq!(virtual_folders.len(), 2);
        for (idx, path) in virtual_folders {
            let expected = displayed_subtree_resources(&virtual_rows, idx);
            assert_eq!(folder_resources(&virtual_root.join(path), &virtual_paths, false), expected);
        }

        // Local file: providers on Windows (ignore_case = true) merge Src and src into one folder node.
        #[cfg(windows)]
        {
            let root = Path::new(r"C:\repo");
            let paths = vec![PathBuf::from(r"C:\repo\Src\a.ts"), PathBuf::from(r"C:\repo\src\b.ts")];
            let rows = tree_rows_with_case(root, &paths, false, true, &|_| false);
            let folders: Vec<(usize, &PathBuf)> = rows
                .iter()
                .enumerate()
                .filter_map(|(idx, row)| match row {
                    TreeRow::Folder { path, .. } => Some((idx, path)),
                    TreeRow::Resource { .. } => None,
                })
                .collect();
            assert_eq!(folders.len(), 1, "case-only folder variants must merge into one node on Windows");
            let (idx, path) = folders[0];
            let mut expected = displayed_subtree_resources(&rows, idx);
            expected.sort_unstable();
            let mut collected = folder_resources(&root.join(path), &paths, true);
            collected.sort_unstable();
            assert_eq!(collected, expected);
            assert_eq!(collected, [0, 1]);
        }
    }

    #[test]
    fn rootless_provider_preserves_absolute_folder_paths_and_collects_resources() {
        let empty_root = Path::new("");
        let posix_paths = vec![PathBuf::from("/repo/src/a.ts")];
        let compact = tree_rows_with_case(empty_root, &posix_paths, true, false, &|_| false);
        assert_eq!(
            compact,
            vec![
                TreeRow::Folder { path: PathBuf::from("/repo").join("src"), label: "/repo/src".into(), depth: 0 },
                TreeRow::Resource { index: 0, depth: 1 },
            ]
        );
        for row in &compact {
            if let TreeRow::Folder { path, .. } = row {
                assert_eq!(folder_resources(&empty_root.join(path), &posix_paths, false), [0]);
            }
        }
        let expanded = tree_rows_with_case(empty_root, &posix_paths, false, false, &|_| false);
        assert_eq!(
            expanded,
            vec![
                TreeRow::Folder { path: PathBuf::from("/repo"), label: "/repo".into(), depth: 0 },
                TreeRow::Folder { path: PathBuf::from("/repo").join("src"), label: "src".into(), depth: 1 },
                TreeRow::Resource { index: 0, depth: 2 },
            ]
        );
        for row in &expanded {
            if let TreeRow::Folder { path, .. } = row {
                assert_eq!(folder_resources(&empty_root.join(path), &posix_paths, false), [0]);
            }
        }

        #[cfg(windows)]
        {
            let resource = Resource { uri: json!({ "scheme": "file", "path": "/C:/repo/src/a.ts" }), ..Resource::default() };
            let win_paths = vec![resource_path(&resource)];
            for compact_mode in [true, false] {
                let rows = tree_rows_with_case(empty_root, &win_paths, compact_mode, true, &|_| false);
                let mut saw_folder = false;
                for row in &rows {
                    if let TreeRow::Folder { path, .. } = row {
                        saw_folder = true;
                        assert_eq!(folder_resources(&empty_root.join(path), &win_paths, true), [0]);
                    }
                }
                assert!(saw_folder);
            }
        }
    }
}
