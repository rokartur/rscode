//! The user extensions folder: `extensions.json` as extensionsProfileScannerService.ts keeps it, the `.obsolete`
//! list and `.vsctmp` folders of extensionManagementService.ts `ExtensionsScanner`, and the install and uninstall
//! tasks of a VSIX (`InstallExtensionInProfileTask`, `UninstallExtensionInProfileTask`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use serde::Serialize;
use serde_json::{Map, Value, json};

use config::registry::Registry;

use crate::allowed_extensions::{self, AllowedExtensions};
use crate::extension_validator::{is_engine_valid, semver_version, validate_extension_manifest};
use crate::stores::{GalleryExtension, STORE_KEY, StoreKind, extension_key, is_folder_name};
use crate::main_thread_configuration::changed_args;
use crate::scan::{ScannedExtension, file_uri, scan_extension};
use crate::session::Session;
use crate::settings_file_system::{schema_changes, schema_contents};
use crate::targz::Package;
use crate::zed_manifest;
use crate::zip::Archive;

/// `DELETED_FOLDER_POSTFIX`.
const DELETED_FOLDER_POSTFIX: &str = ".vsctmp";

pub struct UserExtensions {
    pub folder: PathBuf,
    /// The current profile's `extensions.json`: `<folder>/extensions.json` in the default profile.
    pub extensions_file: PathBuf,
    /// `User/profiles`, whose profiles' `extensions.json` keep an uninstalled extension's folder in use.
    pub profiles_home: Option<PathBuf>,
    pub product_version: String,
    /// `User/globalStorage`, whose `zed.<id>` folder is a Zed extension's work directory.
    pub global_storage: Option<PathBuf>,
    /// `extensions.allowed`, which every install is checked against; everything is allowed until a window or the CLI
    /// sets its list.
    pub allowed: AllowedExtensions,
}

const EXPIRED_WAIVER: &str = "The allowed list changed. Confirm publisher trust and try again.";

fn with_cleanup(error: anyhow::Error, cleanup: anyhow::Result<()>) -> anyhow::Error {
    match cleanup {
        Ok(()) => error,
        Err(failure) => {
            let message = format!("{error}: cleanup failed: {failure:#}");
            error.context(message)
        }
    }
}

#[derive(Debug)]
struct StagedFolder {
    location: PathBuf,
    backup: Option<PathBuf>,
}

impl StagedFolder {
    fn restore(self, user: &UserExtensions, destination: &Path) -> anyhow::Result<()> {
        if self.location == destination && self.backup.is_none() && user.locations_in_profiles().contains(&self.location) {
            return Ok(());
        }
        let deleted = if self.location.try_exists()? { delete_folder(&self.location) } else { Ok(()) };
        if let Some(backup) = self.backup && !destination.try_exists()? {
            std::fs::rename(backup, destination)?;
        }
        deleted
    }
}

#[derive(Debug)]
struct PendingInstall {
    extension: ScannedExtension,
    file: PathBuf,
    entry: Value,
    key: String,
    extracted: Option<StagedFolder>,
    waiver: Option<GalleryExtension>,
}

#[derive(Debug)]
struct ProfileChange {
    file: PathBuf,
    entry: Value,
    replaced: Vec<Value>,
}

impl ProfileChange {
    fn restore(&self, user: &UserExtensions, old: &ScannedExtension) -> anyhow::Result<()> {
        let Some(previous) = self.replaced.iter().find(|entry| user.entry_location(entry) == old.location) else { return Ok(()) };
        // A later install or uninstall owns the profile if our exact entry is gone.
        if !self.file.try_exists()? { return Ok(()) }
        let mut profile = user.read_profile_inner(&self.file, false)?;
        let Some(current) = profile.iter_mut().find(|entry| **entry == self.entry) else { return Ok(()) };
        current.clone_from(previous);
        user.publish_profile(&self.file, &profile, |temp| Ok(std::fs::rename(temp, &self.file)?))?;
        if old.location.starts_with(&user.folder) && let Some(key) = old.location.file_name().and_then(|name| name.to_str()) {
            user.unset_for_removal(key)?;
        }
        user.set_for_removal(std::slice::from_ref(&self.entry))
    }
}

impl PendingInstall {
    fn commit(mut self, user: &UserExtensions) -> anyhow::Result<(ScannedExtension, ProfileChange)> {
        let mut removed_obsolete = false;
        let result = self.check_admission(user).and_then(|()| {
            removed_obsolete = user.unset_for_removal(&self.key)?;
            let file = self.file.clone();
            user.add_to_profile(&file, self.entry.clone(), |temp| {
                user.allowed.publish_checked(|policy| {
                    self.check_admission_with(policy)?;
                    let destination = &self.extension.location;
                    if let Some(folder) = &mut self.extracted {
                        if destination.try_exists()? {
                            let saved = user.folder.join(format!(".{}{}", unique_suffix(), DELETED_FOLDER_POSTFIX));
                            std::fs::rename(destination, &saved).with_context(|| format!("Please restart {} before reinstalling {}.", crate::product_name(), display_name(&self.extension.description)))?;
                            folder.backup = Some(saved);
                        }
                        std::fs::rename(&folder.location, destination)?;
                        folder.location.clone_from(destination);
                    }
                    Ok(std::fs::rename(temp, &file)?)
                })
            })
        });
        let replaced = result.map_err(|mut error| {
            let destination = &self.extension.location;
            if let Some(folder) = self.extracted.take() {
                error = with_cleanup(error, folder.restore(user, destination));
            }
            if removed_obsolete && destination.try_exists().unwrap_or(false) && !user.locations_in_profiles().contains(destination) {
                let restore = user.removed().and_then(|mut removed| {
                    removed.insert(self.key.clone(), json!(true));
                    user.write_removed(&removed)
                });
                error = with_cleanup(error, restore);
            }
            error
        })?;
        let marked = user.set_for_removal(&replaced);
        if let Some(backup) = self.extracted.and_then(|folder| folder.backup) {
            // A leftover hidden backup is safe for startup cleanup.
            let _ = std::fs::remove_dir_all(backup);
        }
        marked?;
        Ok((self.extension, ProfileChange { file: self.file, entry: self.entry, replaced }))
    }

    fn check_admission(&self, user: &UserExtensions) -> anyhow::Result<()> {
        self.check_admission_with(&user.allowed.list())
    }

    fn check_admission_with(&self, policy: &allowed_extensions::List) -> anyhow::Result<()> {
        if let Some(gallery) = &self.waiver {
            anyhow::ensure!(policy.waives_publisher_consent(gallery), EXPIRED_WAIVER);
        }
        if !allowed_extensions::is_exempt(&self.extension) {
            policy.local(&self.extension).map_err(crate::stores::vscode::InstallError::NotAllowed)?;
        }
        Ok(())
    }
}

impl UserExtensions {
    /// The default profile's extensions in `folder`, with no other profiles.
    pub fn new(folder: PathBuf, product_version: &str) -> UserExtensions {
        UserExtensions { extensions_file: folder.join("extensions.json"), folder, global_storage: None, profiles_home: None, product_version: product_version.into(), allowed: AllowedExtensions::default() }
    }

    pub fn clone_for_profile(&self) -> UserExtensions {
        UserExtensions {
            extensions_file: self.extensions_file.clone(),
            folder: self.folder.clone(),
            global_storage: self.global_storage.clone(),
            profiles_home: self.profiles_home.clone(),
            product_version: self.product_version.clone(),
            allowed: self.allowed.clone(),
        }
    }

    /// `scanUserExtensions` without invalid extensions: the profile's entries, with the default profile's application
    /// scoped ones in another profile (`scanExtensionsFromProfile`), one per id as `dedupExtensions` picks it.
    /// An extension that fails validation is left out with its reason on stderr, as the scanner logs it.
    pub fn scan(&self) -> anyhow::Result<Vec<ScannedExtension>> {
        let mut entries = self.profile()?;
        let default_file = self.default_profile_file();
        if self.extensions_file != default_file {
            entries.retain(|entry| !is_application_scoped(entry));
            entries.extend(self.read_profile(&default_file)?.into_iter().filter(|entry| entry["metadata"]["isBuiltin"] == true || is_application_scoped(entry)));
        }
        let mut extensions: Vec<ScannedExtension> = Vec::new();
        for entry in entries {
            let location = self.entry_location(&entry);
            let extension = match self.scan_valid(&location, &entry["metadata"]) {
                Ok(extension) => extension,
                Err(error) => {
                    eprintln!("[extensions] skipping {}: {error:#}", location.display());
                    continue;
                }
            };
            match extensions.iter().position(|other| other.id.eq_ignore_ascii_case(&extension.id)) {
                Some(index) if replaces(&extensions[index], &extension) => extensions[index] = extension,
                Some(_) => {}
                None => extensions.push(extension),
            }
        }
        Ok(extensions)
    }

    /// `install(vsix)`: checks the engine, extracts into `<publisher>.<name>-<version>` and adds it to the profile,
    /// replacing other versions. Returns the installed extension as the host gets it.
    pub fn install_vsix(&self, vsix: &Path) -> anyhow::Result<ScannedExtension> {
        self.prepare_vsix(vsix)?.commit(self).map(|(extension, _)| extension)
    }

    fn prepare_vsix(&self, vsix: &Path) -> anyhow::Result<PendingInstall> {
        let (archive, manifest) = read_vsix(vsix)?;
        self.install(&manifest, None, false, |temp| archive.extract("extension", temp))
    }

    /// An extension folder of another editor (port feature, the settings import): copied as a VSIX is extracted,
    /// without that editor's `__metadata`.
    pub fn install_folder(&self, folder: &Path) -> anyhow::Result<ScannedExtension> {
        self.prepare_folder(folder)?.commit(self).map(|(extension, _)| extension)
    }

    fn prepare_folder(&self, folder: &Path) -> anyhow::Result<PendingInstall> {
        let manifest_file = folder.join("package.json");
        let mut manifest: Value = serde_json::from_slice(&std::fs::read(&manifest_file).with_context(|| format!("reading {}", manifest_file.display()))?)?;
        manifest.as_object_mut().context("package.json is not an object")?.remove("__metadata");
        self.install(&manifest, None, false, |temp| {
            copy_folder(folder, temp)?;
            Ok(std::fs::write(temp.join("package.json"), serde_json::to_vec(&manifest)?)?)
        })
    }

    /// `InstallGalleryExtensionTask`: the downloaded package of `gallery` (a VSIX, or a Zed package), which must be the
    /// extension and version it names. The same version already installed only gets the store's metadata.
    pub fn install_gallery(&self, package: &Path, gallery: &GalleryExtension) -> anyhow::Result<ScannedExtension> {
        self.install_gallery_with_consent(package, gallery, false)?.commit(self).map(|(extension, _)| extension)
    }

    fn install_gallery_with_consent(&self, package: &Path, gallery: &GalleryExtension, waived_by_list: bool) -> anyhow::Result<PendingInstall> {
        anyhow::ensure!(!waived_by_list || self.allowed.waives_publisher_consent(gallery), EXPIRED_WAIVER);
        match gallery.store_kind {
            StoreKind::Static => {
                let (archive, manifest) = crate::stores::static_registry::checked_archive(
                    std::fs::read(package)?,
                    gallery,
                )?;
                self.install(&manifest, Some(gallery), waived_by_list, |temp| {
                    archive.extract("extension", temp)?;
                    let extracted: Value =
                        serde_json::from_slice(&std::fs::read(temp.join("package.json"))?)?;
                    anyhow::ensure!(extracted == manifest, "Conflicting package manifests");
                    Ok(())
                })
            }
            StoreKind::VsCode => {
                let (archive, manifest) = read_vsix(package)?;
                self.install(&manifest, Some(gallery), waived_by_list, |temp| archive.extract("extension", temp))
            }
            StoreKind::Zed => {
                let package = Package::open(&std::fs::read(package).with_context(|| format!("reading {}", package.display()))?)?;
                package.check_extension()?;
                let text = package.file(zed_manifest::FILE_NAME).context("extension.toml not found in the package")?;
                let manifest = zed_manifest::description(&zed_manifest::parse(&String::from_utf8_lossy(text))?)?;
                self.install(&manifest, Some(gallery), waived_by_list, |temp| {
                    package.extract(temp)?;
                    if !zed_manifest::is_package(temp) || std::fs::read(temp.join(zed_manifest::FILE_NAME))? != text {
                        bail!("The Zed package has conflicting manifests.");
                    }
                    Ok(())
                })
            }
        }
    }

    /// `fill` writes the extension's files into the temporary folder that becomes its location.
    fn install(&self, manifest: &Value, gallery: Option<&GalleryExtension>, waived_by_list: bool, fill: impl FnOnce(&Path) -> anyhow::Result<()>) -> anyhow::Result<PendingInstall> {
        crate::scan::validate_wasm_entry(manifest)?;
        crate::stores::static_registry::check_engine(manifest, &self.product_version)?;
        let id = gallery_extension_id(manifest);
        let version = manifest["version"].as_str().unwrap_or_default();
        if let Some(gallery) = gallery
            && (!gallery.id.eq_ignore_ascii_case(&id) || gallery.version != version)
        {
            bail!("Cannot install '{}' extension because of manifest mismatch with Marketplace", gallery.id);
        }
        // Every install ends here (a VSIX, a store's package, another editor's folder, from a window or the CLI), so
        // this is where `extensions.allowed` cannot be passed by. extensionManagementService.ts `install(vsix)` asks
        // about the id and version; a store's package is asked about as `isValidVersion` asks, with its pre-release
        // flag and platform.
        let check_policy = || -> anyhow::Result<()> {
            let policy = self.allowed.list();
            if let Some(gallery) = gallery {
                anyhow::ensure!(!waived_by_list || policy.waives_publisher_consent(gallery), EXPIRED_WAIVER);
            }
            match gallery {
                Some(gallery) => policy.gallery(gallery),
                None => policy.vsix(&id, manifest),
            }.map_err(crate::stores::vscode::InstallError::NotAllowed)?;
            Ok(())
        };
        check_policy()?;
        if manifest["engines"].get("rscode").is_some() {
            validate_extension_manifest(&self.product_version, None, manifest, false).map_err(anyhow::Error::msg)?;
        }
        if let Some(engine) = manifest["engines"]["vscode"].as_str().filter(|engine| !engine.is_empty())
            && !is_engine_valid(engine, &self.product_version, None)
        {
            bail!("Unable to install extension '{id}' as it is not compatible with {} '{}'.", crate::product_name(), self.product_version);
        }
        let mut key = gallery.map_or_else(|| format!("{id}-{version}"), extension_key);
        // Activate a fresh verified directory only after extraction succeeds. Other profiles may
        // still reference the same id/version from a different source or a local VSIX.
        if gallery.is_some_and(|g| g.store_kind == StoreKind::Static) {
            key.push_str(&format!("-registry-{}", unique_suffix()));
        }
        // The folder name comes from the VSIX: a `/` or `..` in `name` or `version` would reach outside the folder.
        if !is_folder_name(&key) {
            bail!("VSIX invalid: '{key}' is not a valid extension folder name.");
        }
        // `installExtensions`: an application scoped extension installs into the default profile, so the one it
        // replaces is the default profile's application scoped entry before the profile's own.
        let default_file = self.default_profile_file();
        let defaults = self.read_profile_inner(&default_file, false)?;
        let profile = self.read_profile_inner(&self.extensions_file, false)?;
        let same_id = |entry: &&Value| entry_id(entry).eq_ignore_ascii_case(&id);
        let existing = defaults.iter().filter(|entry| is_application_scoped(entry)).find(same_id).or_else(|| profile.iter().find(same_id));
        let application_scoped = is_language_pack(manifest) || existing.is_some_and(|existing| is_application_scoped(existing) || existing["metadata"]["isBuiltin"] == true);

        let mut metadata = Map::new();
        metadata.insert("isBuiltin".into(), json!(existing.is_some_and(|entry| entry["metadata"]["isBuiltin"] == true)));
        if let Some(existing) = existing {
            for key in ["isApplicationScoped", "isMachineScoped", "pinned"] {
                metadata.insert(key.into(), json!(existing["metadata"][key] == true));
            }
        }
        if application_scoped {
            metadata.insert("isApplicationScoped".into(), json!(true));
        }
        metadata.insert("installedTimestamp".into(), json!(now_millis()));
        metadata.insert("source".into(), json!(if gallery.is_some() { "gallery" } else { "vsix" }));
        let location = self.folder.join(&key);
        let extract = match gallery {
            None => {
                metadata.insert("isPreReleaseVersion".into(), json!(false));
                true
            }
            Some(gallery) => {
                let has_pre_release = existing.is_some_and(|existing| existing["metadata"]["hasPreReleaseVersion"] == true);
                let pre_release = existing.is_some_and(|existing| existing["metadata"]["preRelease"] == true);
                for (key, value) in [("id", &gallery.uuid), ("publisherId", &gallery.publisher_id)] {
                    if !value.is_empty() {
                        metadata.insert(key.into(), json!(value));
                    }
                }
                metadata.insert("publisherDisplayName".into(), json!(gallery.publisher_display_name));
                if !gallery.store.is_empty() {
                    metadata.insert(STORE_KEY.into(), json!(gallery.store));
                }
                if gallery.store_kind == StoreKind::Static {
                    metadata.insert("registrySource".into(), json!(gallery.publisher_authority.as_ref().context("Missing registry identity")?));
                }
                metadata.insert("targetPlatform".into(), json!(gallery.target_platform));
                metadata.insert("updated".into(), json!(existing.is_some()));
                metadata.insert("private".into(), json!(gallery.private));
                metadata.insert("isPreReleaseVersion".into(), json!(gallery.is_pre_release_version));
                metadata.insert("hasPreReleaseVersion".into(), json!(has_pre_release || gallery.is_pre_release_version));
                metadata.insert("preRelease".into(), json!(gallery.is_pre_release_version || pre_release));
                // A version marked as removed comes back as it is (`unsetIfRemoved`); else it is extracted.
                let was_removed = self.removed()?.contains_key(&key);
                let installed = existing.is_some_and(|existing| existing["version"] == version);
                // An obsolete folder no longer has a profile recording its source. Re-extract unsigned packages.
                let zed = gallery.store_kind == StoreKind::Zed || zed_manifest::is_package(&location);
                let registry = gallery.store_kind == StoreKind::Static;
                if location.exists() && self.entries_in_profiles().iter().any(|entry| {
                    self.entry_location(entry) == location && ((zed && entry["metadata"][STORE_KEY] != gallery.store)
                        || entry["metadata"].get("registrySource") != metadata.get("registrySource"))
                }) {
                    bail!("Cannot replace '{id}' while another store supplies this version in a profile.");
                }
                !(was_removed && !zed && !registry || installed) || !is_extension_folder(&location)
            }
        };
        let file = if application_scoped { &default_file } else { &self.extensions_file };
        // A second window can rebuild a missing default profile from visible folders before admission.
        let extracted = extract.then(|| self.extract(fill)).transpose()?.map(|location| StagedFolder { location, backup: None });
        let metadata = Value::Object(metadata);
        let scan_location = extracted.as_ref().map_or(&location, |folder| &folder.location);
        let mut extension = match self.removed().and_then(|_| check_policy()).and_then(|()| self.scan_valid(scan_location, &metadata)) {
            Ok(extension) => extension,
            Err(error) => return Err(with_cleanup(error, extracted.map_or(Ok(()), |folder| folder.restore(self, &location)))),
        };
        if scan_location != &location {
            extension.location.clone_from(&location);
            Arc::make_mut(&mut extension.description)["extensionLocation"] = file_uri(&location);
        }
        Ok(PendingInstall {
            extension, file: file.clone(), entry: profile_entry(&id, version, &location, metadata),
            key, extracted, waiver: gallery.filter(|_| waived_by_list).cloned(),
        })
    }

    /// `UninstallExtensionInProfileTask`, then the folder is marked for removal as no profile has it
    /// (ExtensionsWatcher `deleteExtensions`); the next start deletes it.
    /// An application scoped extension leaves the default profile, so every profile.
    pub fn uninstall(&self, id: &str) -> anyhow::Result<()> {
        let default_file = self.default_profile_file();
        let application_scoped = self.read_profile(&default_file)?.iter().any(|entry| is_application_scoped(entry) && entry_id(entry).eq_ignore_ascii_case(id));
        let file = if application_scoped { &default_file } else { &self.extensions_file };
        let mut profile = self.read_profile(file)?;
        let removed: Vec<Value> = profile.extract_if(.., |entry| entry_id(entry).eq_ignore_ascii_case(id)).collect();
        if removed.is_empty() {
            bail!("Extension '{id}' is not installed.");
        }
        self.write_profile(file, &profile)?;
        self.set_for_removal(&removed)?;
        let zed_package = removed.iter().any(|entry| zed_manifest::is_package(&self.entry_location(entry)));
        if zed_package && is_folder_name(id) && let Some(global_storage) = &self.global_storage {
            let listed = self.entries_in_profiles().iter().any(|entry| entry_id(entry).eq_ignore_ascii_case(id));
            if !listed {
                let _ = std::fs::remove_dir_all(global_storage.join(id.to_lowercase()));
            }
        }
        Ok(())
    }

    /// `toggleApplicationScope` from this profile: an application scoped extension stays in the default profile and
    /// this one only; another one joins the default profile as application scoped (`copyExtension`).
    pub fn toggle_application_scope(&self, id: &str) -> anyhow::Result<()> {
        let default_file = self.default_profile_file();
        let mut defaults = self.read_profile(&default_file)?;
        if let Some(entry) = defaults.iter_mut().find(|entry| is_application_scoped(entry) && entry_id(entry).eq_ignore_ascii_case(id)) {
            entry["metadata"]["isApplicationScoped"] = json!(false);
            let entry = entry.clone();
            self.write_profile(&default_file, &defaults)?;
            if self.extensions_file != default_file {
                self.copy_to_profile(&self.extensions_file, &entry, false)?;
            }
            return Ok(());
        }
        let profile = self.profile()?;
        let entry = profile.iter().find(|entry| entry_id(entry).eq_ignore_ascii_case(id)).with_context(|| format!("Extension '{id}' is not installed."))?;
        self.copy_to_profile(&default_file, entry, true)
    }

    /// `copyExtension`: the entry joins the profile `file` with the metadata of the entry it replaces, its own and
    /// `isApplicationScoped`.
    fn copy_to_profile(&self, file: &Path, entry: &Value, application_scoped: bool) -> anyhow::Result<()> {
        let id = entry_id(entry);
        let target = self.read_profile(file)?.into_iter().find(|target| entry_id(target).eq_ignore_ascii_case(id));
        let mut metadata = target.and_then(|target| target["metadata"].as_object().cloned()).unwrap_or_default();
        metadata.extend(entry["metadata"].as_object().cloned().unwrap_or_default());
        metadata.insert("isApplicationScoped".into(), json!(application_scoped));
        let installed = profile_entry(id, entry["version"].as_str().unwrap_or_default(), &self.entry_location(entry), Value::Object(metadata));
        let replaced = self.add_to_profile(file, installed, |temp| Ok(std::fs::rename(temp, file)?))?;
        self.set_for_removal(&replaced)
    }

    /// `ExtensionsScanner.cleanUp` at startup: deletes `.vsctmp` folders and the folders marked as removed.
    pub fn clean_up(&self) -> anyhow::Result<()> {
        let Ok(children) = std::fs::read_dir(&self.folder) else { return Ok(()) };
        for child in children.flatten() {
            if child.file_name().to_string_lossy().ends_with(DELETED_FOLDER_POSTFIX) && child.path().is_dir() {
                let _ = std::fs::remove_dir_all(child.path());
            }
        }
        let removed = self.removed()?;
        let in_use = self.locations_in_profiles();
        for key in removed.keys() {
            let location = self.folder.join(key);
            // Only folders the installer wrote (with `installedTimestamp`) are deleted.
            let installed = scan_extension(&location, false).is_ok_and(|extension| extension.description["__metadata"]["installedTimestamp"].is_number());
            if installed && delete_folder(&location).is_ok() {
                self.unset_for_removal(key)?;
                continue;
            }
            // Older versions wrote `<id>-<version>` even when the gallery folder had a platform suffix.
            // Match the manifest as well as the prefix, and leave anything another profile still uses alone.
            let Some((id, version)) = key.rsplit_once('-') else { continue };
            if version.is_empty() || !version.as_bytes()[0].is_ascii_digit() { continue }
            let candidates: Vec<PathBuf> = std::fs::read_dir(&self.folder).into_iter().flatten().flatten()
                .map(|child| child.path())
                .filter(|path| path.is_dir() && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&format!("{key}-"))))
                .filter(|path| scan_extension(path, false).is_ok_and(|extension| {
                    extension.id.eq_ignore_ascii_case(id)
                        && extension.description["version"].as_str() == Some(version)
                        && extension.description["__metadata"]["installedTimestamp"].is_number()
                }))
                .collect();
            if candidates.iter().any(|path| in_use.contains(path)) { continue }
            let mut deleted = true;
            for candidate in candidates {
                if delete_folder(&candidate).is_err() { deleted = false; }
            }
            if deleted { self.unset_for_removal(key)?; }
        }
        Ok(())
    }

    /// The profile's entries; without `extensions.json` the default profile adds the folder's extensions first
    /// (`doInitializeDefaultProfileExtensions`), another profile starts empty.
    fn profile(&self) -> anyhow::Result<Vec<Value>> {
        self.read_profile(&self.extensions_file)
    }

    fn read_profile(&self, file: &Path) -> anyhow::Result<Vec<Value>> {
        self.read_profile_inner(file, true)
    }

    fn read_profile_inner(&self, file: &Path, initialize: bool) -> anyhow::Result<Vec<Value>> {
        match std::fs::read_to_string(file) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && file != self.default_profile_file() => Ok(Vec::new()),
            Ok(text) if text.trim().is_empty() => Ok(Vec::new()),
            Ok(text) => match serde_json::from_str(&text)? {
                Value::Array(entries) => Ok(entries),
                _ => bail!("Invalid extensions content in {}", file.display()),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => self.initialize_profile(initialize),
            Err(error) => Err(error.into()),
        }
    }

    fn initialize_profile(&self, persist: bool) -> anyhow::Result<Vec<Value>> {
        let removed = self.removed()?;
        let mut entries = Vec::new();
        for child in std::fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let name = child.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || removed.contains_key(&name) || !is_extension_folder(&child.path()) {
                continue;
            }
            let Ok(extension) = scan_extension(&child.path(), false) else { continue };
            let version = extension.description["version"].as_str().unwrap_or_default().to_owned();
            let mut metadata = extension.description.get("__metadata").cloned().unwrap_or(Value::Null);
            // Rebuilding a missing profile must not promote package metadata to a trusted exemption.
            if let Some(metadata) = metadata.as_object_mut() {
                metadata.remove("isBuiltin");
                metadata.remove("publisherDisplayName");
            }
            entries.push(profile_entry(&extension.id.to_lowercase(), &version, &child.path(), metadata));
        }
        if persist && self.folder.is_dir() {
            // An install may have published its profile since the scan found it missing.
            let file = self.default_profile_file();
            match std::fs::OpenOptions::new().write(true).create_new(true).open(file) {
                Ok(mut profile) => {
                    use std::io::Write;
                    profile.write_all(&serde_json::to_vec(&entries)?)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(entries)
    }

    /// `addExtensionsToProfile`: stage the new profile and return displaced entries for removal only after publication.
    fn add_to_profile(&self, file: &Path, installed: Value, publish: impl FnOnce(&Path) -> anyhow::Result<()>) -> anyhow::Result<Vec<Value>> {
        let created = !file.try_exists()?;
        let mut profile = self.read_profile_inner(file, false)?;
        let mut replaced: Vec<Value> = profile.extract_if(.., |entry| entry_id(entry).eq_ignore_ascii_case(entry_id(&installed))).collect();
        // A missing default profile is inferred from disk, possibly including a reused folder.
        if created {
            replaced.retain(|entry| self.entry_location(entry) != self.entry_location(&installed));
        }
        profile.push(installed);
        self.publish_profile(file, &profile, publish)?;
        Ok(replaced)
    }

    fn publish_profile(&self, file: &Path, profile: &[Value], publish: impl FnOnce(&Path) -> anyhow::Result<()>) -> anyhow::Result<()> {
        let temp = file.with_file_name(format!(".extensions-{}.json", unique_suffix()));
        if let Err(error) = self.write_profile(&temp, profile).and_then(|()| publish(&temp)) {
            let cleanup = match std::fs::remove_file(temp) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            };
            return Err(with_cleanup(error, cleanup));
        }
        Ok(())
    }

    fn write_profile(&self, file: &Path, entries: &[Value]) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.folder)?;
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(std::fs::write(file, serde_json::to_string(entries)?)?)
    }

    /// The default profile's `extensions.json`, which also lists the application scoped extensions of every profile.
    fn default_profile_file(&self) -> PathBuf {
        self.folder.join("extensions.json")
    }

    fn entry_location(&self, entry: &Value) -> PathBuf {
        match entry["relativeLocation"].as_str() {
            Some(relative) if !relative.is_empty() => self.folder.join(relative),
            _ => PathBuf::from(config::uri::json_fs_path(&entry["location"])),
        }
    }

    /// A user extension as `toExtensionDescription` makes it, after `validateExtensionManifest`.
    fn scan_valid(&self, location: &Path, profile_metadata: &Value) -> anyhow::Result<ScannedExtension> {
        let mut extension = scan_extension(location, false)?;
        crate::stores::static_registry::check_engine(&extension.description, &self.product_version)?;
        let description = Arc::make_mut(&mut extension.description).as_object_mut().expect("package.json is an object");
        description.remove("registrySource");
        description.remove("publisherDisplayName");
        let mut metadata = description.remove("__metadata").unwrap_or(json!({}));
        if let (Some(metadata), Some(profile)) = (metadata.as_object_mut(), profile_metadata.as_object()) {
            metadata.extend(profile.clone());
        }
        if let Err(error) = validate_extension_manifest(&self.product_version, None, &extension.description, false) {
            bail!("{error}");
        }
        let description = Arc::make_mut(&mut extension.description);
        if let Some(uuid) = metadata["id"].as_str() {
            description["uuid"] = json!(uuid);
            description["identifier"]["uuid"] = json!(uuid);
        }
        if let Some(name) = profile_metadata["publisherDisplayName"].as_str() {
            description["publisherDisplayName"] = json!(name);
        }
        if let Some(platform) = metadata["targetPlatform"].as_str() {
            description["targetPlatform"] = json!(platform);
        }
        if let Some(source) = profile_metadata["registrySource"].as_str() {
            description["registrySource"] = json!(source);
        }
        if let Some(store) = metadata[STORE_KEY].as_str() {
            description[STORE_KEY] = json!(store);
        }
        description["isBuiltin"] = json!(profile_metadata["isBuiltin"] == true);
        description["isUnderDevelopment"] = json!(false);
        description["isUserBuiltin"] = json!(profile_metadata["isBuiltin"] == true);
        description["isApplicationScoped"] = json!(metadata["isApplicationScoped"] == true);
        if let Some(preview) = metadata["isPreReleaseVersion"].as_bool() {
            description["isPreReleaseVersion"] = json!(preview);
        }
        description["preRelease"] = json!(metadata["preRelease"] == true);
        Ok(extension)
    }

    /// `extractUserExtension`: into a `.<id>` folder first, `__metadata` written, then renamed into place. A Zed
    /// package keeps `__metadata` in `__metadata.json`, as it has no package.json.
    fn extract(&self, fill: impl FnOnce(&Path) -> anyhow::Result<()>) -> anyhow::Result<PathBuf> {
        let temp = self.folder.join(format!(".{}", unique_suffix()));
        std::fs::create_dir_all(&temp)?;
        let extracted = fill(&temp).and_then(|()| {
            let size = folder_size(&temp);
            let installed = |metadata: &mut Value| {
                metadata["installedTimestamp"] = json!(now_millis());
                metadata["size"] = json!(size);
            };
            if zed_manifest::is_package(&temp) {
                let mut metadata = json!({});
                installed(&mut metadata);
                std::fs::write(temp.join(zed_manifest::METADATA_FILE), serde_json::to_vec_pretty(&metadata)?)?;
                zed_manifest::scan(&temp)?;
                return Ok(());
            }
            let manifest_file = temp.join("package.json");
            let mut manifest: Value = serde_json::from_slice(&std::fs::read(&manifest_file)?)?;
            installed(manifest.as_object_mut().context("package.json is not an object")?.entry("__metadata").or_insert(json!({})));
            let mut text = Vec::new();
            manifest.serialize(&mut serde_json::Serializer::with_formatter(&mut text, serde_json::ser::PrettyFormatter::with_indent(b"\t")))?;
            std::fs::write(&manifest_file, text)?;
            Ok(())
        });
        if extracted.is_err() {
            let _ = std::fs::remove_dir_all(&temp);
        }
        extracted.map(|()| temp)
    }

    /// `.obsolete`: extension keys mapped to `true`.
    fn removed(&self) -> anyhow::Result<Map<String, Value>> {
        match std::fs::read_to_string(self.folder.join(".obsolete")) {
            Ok(text) => Ok(serde_json::from_str(&text).unwrap_or_default()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn write_removed(&self, removed: &Map<String, Value>) -> anyhow::Result<()> {
        let file = self.folder.join(".obsolete");
        if removed.is_empty() {
            return match std::fs::remove_file(file) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            };
        }
        let temp = self.folder.join(format!(".obsolete.{}", unique_suffix()));
        let result = std::fs::write(&temp, serde_json::to_vec(removed)?).and_then(|()| std::fs::rename(&temp, file));
        if result.is_err() {
            let _ = std::fs::remove_file(temp);
        }
        Ok(result?)
    }

    /// ExtensionsWatcher `deleteExtensions`: only a folder no profile lists any more is marked.
    fn set_for_removal(&self, entries: &[Value]) -> anyhow::Result<()> {
        let mut removed = self.removed()?;
        let in_use = self.locations_in_profiles();
        for entry in entries {
            let location = self.entry_location(entry);
            if location.exists() && !in_use.contains(&location) {
                let key = location.file_name().map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{}-{}", entry_id(entry).to_lowercase(), entry["version"].as_str().unwrap_or_default()));
                removed.insert(key, json!(true));
            }
        }
        self.write_removed(&removed)
    }

    fn locations_in_profiles(&self) -> Vec<PathBuf> {
        self.entries_in_profiles().iter().map(|entry| self.entry_location(entry)).collect()
    }

    /// The entries of every profile's `extensions.json`.
    fn entries_in_profiles(&self) -> Vec<Value> {
        let profiles = self.profiles_home.as_ref().and_then(|home| std::fs::read_dir(home).ok());
        let profile_files = profiles.into_iter().flatten().flatten().map(|profile| profile.path().join("extensions.json"));
        let mut entries = Vec::new();
        for file in std::iter::once(self.folder.join("extensions.json")).chain(profile_files) {
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            entries.extend(serde_json::from_str::<Vec<Value>>(&text).unwrap_or_default());
        }
        entries
    }

    fn unset_for_removal(&self, key: &str) -> anyhow::Result<bool> {
        let mut removed = self.removed()?;
        let changed = removed.remove(key).is_some();
        if changed {
            self.write_removed(&removed)?;
        }
        Ok(changed)
    }
}

#[derive(Debug)]
pub enum Job {
    InstallVsix(PathBuf),
    InstallGallery { path: PathBuf, gallery: Box<GalleryExtension>, waived_by_list: bool },
    InstallFolder(PathBuf),
    Uninstall(String),
    /// An enablement change: the extensions to start and the ids to stop, nothing on disk.
    Delta(Vec<ScannedExtension>, Vec<String>),
}

/// The window's extensions: the built-ins, the user folder and what the host runs.
pub struct WindowExtensions {
    pub builtins: Vec<ScannedExtension>,
    pub user: UserExtensions,
    pub running: Vec<ScannedExtension>,
    pub proposed_api: crate::proposed_api::ProposedApi,
}

impl WindowExtensions {
    /// Runs `job` on disk, then `_deltaExtensions`: the configuration extension point, then the host.
    /// Answers the running extensions afterwards; an extension that already activated stays until a restart.
    pub fn run(&mut self, session: &mut Session, job: Job) -> anyhow::Result<Vec<ScannedExtension>> {
        let install = match job {
            Job::InstallVsix(vsix) => self.user.prepare_vsix(&vsix)?,
            Job::InstallGallery { path, gallery, waived_by_list } => self.user.install_gallery_with_consent(&path, &gallery, waived_by_list)?,
            Job::InstallFolder(folder) => self.user.prepare_folder(&folder)?,
            Job::Uninstall(id) => {
                self.user.uninstall(&id)?;
                let builtin = self.builtins.iter().find(|builtin| builtin.id.eq_ignore_ascii_case(&id)).cloned();
                return self.apply_delta(session, builtin.into_iter().collect(), vec![id], None);
            }
            Job::Delta(to_add, to_remove) => return self.apply_delta(session, to_add, to_remove, None),
        };
        self.admit(session, install)
    }

    fn admit(&mut self, session: &mut Session, install: PendingInstall) -> anyhow::Result<Vec<ScannedExtension>> {
        let published = install.commit(&self.user)?;
        self.admit_published(session, published)
    }

    fn admit_published(&mut self, session: &mut Session, (extension, change): (ScannedExtension, ProfileChange)) -> anyhow::Result<Vec<ScannedExtension>> {
        let id = extension.id.clone();
        self.apply_delta(session, vec![extension], vec![id], Some(&change))
    }

    fn apply_delta(&mut self, session: &mut Session, mut to_add: Vec<ScannedExtension>, mut to_remove: Vec<String>, installing: Option<&ProfileChange>) -> anyhow::Result<Vec<ScannedExtension>> {
        let policy = self.user.allowed.list();
        let refusal = std::cell::Cell::new(None);
        let permitted = |extension: &ScannedExtension, decision: Result<(), allowed_extensions::NotAllowed>| {
            if let Err(reason) = decision {
                if installing.is_some_and(|change| entry_id(&change.entry).eq_ignore_ascii_case(&extension.id)) {
                    refusal.set(Some(reason));
                }
                return false;
            }
            true
        };
        let refused: std::collections::HashSet<_> = to_add.extract_if(.., |extension| {
            !allowed_extensions::is_exempt(extension) && !permitted(extension, policy.local(extension))
        }).map(|extension| extension.id.to_lowercase()).collect();
        to_remove.retain(|id| !refused.contains(&id.to_lowercase()) || !self.running.iter().any(|running| {
            running.id.eq_ignore_ascii_case(id) && (allowed_extensions::is_exempt(running) || policy.local(running).is_ok())
        }));
        self.proposed_api.update_enabled_api_proposals(&mut to_add);
        let (to_add, to_remove) = session.applicable_delta(&to_add, &to_remove);
        let schemas_before = session.configuration.as_ref().map(|configuration| schema_contents(&configuration.settings.lock().unwrap()));
        let allowed = self.user.allowed.clone();
        let replaced: Vec<_> = self.running.iter().filter(|old| {
            to_add.iter().any(|new| new.id.eq_ignore_ascii_case(&old.id)) && to_remove.contains(&old.id.to_lowercase())
        }).cloned().collect();
        let revoked = self.commit_delta(session, to_add, to_remove, |extension| {
            allowed_extensions::is_exempt(extension) || permitted(extension, allowed.local(extension))
        })?;
        let compensation = if revoked.is_empty() {
            Ok(())
        } else {
            let policy = self.user.allowed.list();
            let restore: Vec<_> = replaced.iter().filter(|old| {
                revoked.contains(&old.id.to_lowercase()) && (allowed_extensions::is_exempt(old) || policy.local(old).is_ok())
            }).collect();
            let restored_install = installing.and_then(|change| {
                restore.iter().copied().find(|old| old.id.eq_ignore_ascii_case(entry_id(&change.entry))).map(|old| (change, old))
            });
            let permitted_now = |extension: &ScannedExtension| allowed_extensions::is_exempt(extension) || allowed.local(extension).is_ok();
            self.commit_delta(session, restore, revoked, permitted_now).and_then(|mut denied| {
                // Removing a denied restore can remap retained Zed extensions, which also need a live check.
                while !denied.is_empty() {
                    denied = self.commit_delta(session, Vec::new(), denied, permitted_now)?;
                }
                if let Some((change, old)) = restored_install && self.running.iter().any(|running| running.location == old.location) {
                    change.restore(&self.user, old)?;
                }
                Ok(())
            })
        };
        if let (Some(before), Some(configuration)) = (schemas_before, &session.configuration) {
            let after = schema_contents(&configuration.settings.lock().unwrap());
            if let Some(event) = schema_changes(&before, &after) {
                session.notify("ExtHostFileSystemEventService", "$onFileEvent", vec![event]);
            }
        }
        compensation?;
        if let Some(reason) = refusal.take() {
            return Err(crate::stores::vscode::InstallError::NotAllowed(reason).into());
        }
        Ok(self.running.clone())
    }

    fn commit_delta(
        &mut self, session: &mut Session, to_add: Vec<&ScannedExtension>, mut to_remove: Vec<String>,
        can_activate: impl Fn(&ScannedExtension) -> bool,
    ) -> anyhow::Result<Vec<String>> {
        let mut next_running = self.running.clone();
        next_running.retain(|extension| !to_remove.contains(&extension.id.to_lowercase()));
        let kept = next_running.len();
        next_running.extend(to_add.into_iter().cloned());
        let remapped: Vec<_> = zed_manifest::resolve_language_ids(&mut next_running, &[]).into_iter().filter(|index| *index < kept).collect();
        to_remove.extend(remapped.iter().map(|index| next_running[*index].id.to_lowercase()));
        let to_add: Vec<_> = remapped.iter().map(|index| &next_running[*index]).chain(&next_running[kept..]).collect();
        Self::update_configuration(session, &next_running);
        let revoked = session.delta_extensions(&to_add, &to_remove, can_activate).inspect_err(|_| Self::update_configuration(session, &self.running))?;
        self.running = next_running;
        Ok(revoked)
    }

    fn update_configuration(session: &mut Session, running: &[ScannedExtension]) {
        if let Some(configuration) = &session.configuration {
            let described: Vec<(&str, &Value)> = running.iter().map(|extension| (extension.id.as_str(), &*extension.description)).collect();
            let mut settings = configuration.settings.lock().unwrap();
            let change = settings.set_registry(Registry::with_extensions(&described));
            let args = changed_args(&settings, configuration.send_scopes, &change);
            drop(settings);
            if !change.is_empty() {
                session.notify("ExtHostConfiguration", "$acceptConfigurationChanged", args);
            }
        }
    }
}

/// `dedupExtensions`: a user extension replaces the built-in with its id unless the built-in is newer.
pub fn add_user_extensions(extensions: &mut Vec<ScannedExtension>, user: Vec<ScannedExtension>) {
    for extension in user {
        match extensions.iter().position(|other| other.id.eq_ignore_ascii_case(&extension.id)) {
            Some(index) if version_of(&extensions[index]) > version_of(&extension) => {}
            Some(index) => extensions[index] = extension,
            None => extensions.push(extension),
        }
    }
}

/// `getManifest(vsix)`: the VSIX's `extension/package.json`.
pub fn vsix_manifest(vsix: &Path) -> anyhow::Result<Value> {
    Ok(read_vsix(vsix)?.1)
}

fn read_vsix(vsix: &Path) -> anyhow::Result<(Archive, Value)> {
    let archive = Archive::open(std::fs::read(vsix).with_context(|| format!("reading {}", vsix.display()))?)?;
    let manifest_entry = archive.entry("extension/package.json").context("extension/package.json not found in zip")?;
    let manifest = serde_json::from_slice(&archive.read(manifest_entry)?).map_err(|_| anyhow::anyhow!("VSIX invalid: package.json is not a JSON file."))?;
    Ok((archive, manifest))
}

/// A folder an extension was extracted into: a VS Code extension's package.json or a Zed package's extension.toml.
fn is_extension_folder(folder: &Path) -> bool {
    folder.join("package.json").is_file() || folder.join(zed_manifest::FILE_NAME).is_file()
}

/// `getGalleryExtensionId`: lowercase `<publisher>.<name>`.
pub fn gallery_extension_id(manifest: &Value) -> String {
    let publisher = manifest["publisher"].as_str().unwrap_or("undefined_publisher");
    format!("{}.{}", publisher.to_lowercase(), manifest["name"].as_str().unwrap_or_default().to_lowercase())
}

/// `IStoredProfileExtension`: the old `location` is kept beside `relativeLocation` so old clients can read it.
fn profile_entry(id: &str, version: &str, location: &Path, metadata: Value) -> Value {
    let relative = location.file_name().map(|name| name.to_string_lossy().into_owned());
    let mut entry = json!({ "identifier": { "id": id }, "version": version, "location": file_uri(location), "relativeLocation": relative });
    if let Some(uuid) = metadata["id"].as_str() {
        entry["identifier"]["uuid"] = json!(uuid);
    }
    if !metadata.is_null() {
        entry["metadata"] = metadata;
    }
    entry
}

fn entry_id(entry: &Value) -> &str {
    entry["identifier"]["id"].as_str().unwrap_or_default()
}

/// `dedupExtensions` `pick` between two user copies of one id: the application scoped one, else the later version.
fn replaces(existing: &ScannedExtension, extension: &ScannedExtension) -> bool {
    let scoped = |extension: &ScannedExtension| extension.description["isApplicationScoped"] == true;
    match (scoped(existing), scoped(extension)) {
        (true, false) => false,
        (false, true) => true,
        _ => version_of(existing) < version_of(extension),
    }
}

fn is_application_scoped(entry: &Value) -> bool {
    entry["metadata"]["isApplicationScoped"] == true
}

/// extensions.ts `isApplicationScopedExtension`: a language pack applies to every profile.
fn is_language_pack(manifest: &Value) -> bool {
    manifest["contributes"]["localizations"].as_array().is_some_and(|localizations| !localizations.is_empty())
}

fn version_of(extension: &ScannedExtension) -> Option<semver::Version> {
    semver_version(extension.description["version"].as_str().unwrap_or_default())
}

fn display_name(manifest: &Value) -> &str {
    manifest["displayName"].as_str().or(manifest["name"].as_str()).unwrap_or_default()
}

/// `deleteExtensionFromLocation`: renamed to `<name>.<suffix>.vsctmp` first, so a half-deleted folder is never scanned.
fn delete_folder(location: &Path) -> anyhow::Result<()> {
    let name = location.file_name().context("extension folder has no name")?.to_string_lossy();
    let renamed = location.with_file_name(format!("{name}.{}{DELETED_FOLDER_POSTFIX}", unique_suffix()));
    std::fs::rename(location, &renamed)?;
    Ok(std::fs::remove_dir_all(renamed)?)
}

/// Symbolic links are copied as links.
fn copy_folder(from: &Path, to: &Path) -> anyhow::Result<()> {
    for child in std::fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let child = child?;
        let target = to.join(child.file_name());
        let kind = child.file_type()?;
        if kind.is_symlink() {
            let link = std::fs::read_link(child.path())?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(link, &target)?;
            // Node's `fs.symlink` without a type on Windows: a directory link when the target is a directory.
            #[cfg(windows)]
            match child.path().is_dir() {
                true => std::os::windows::fs::symlink_dir(link, &target)?,
                false => std::os::windows::fs::symlink_file(link, &target)?,
            }
        } else if kind.is_dir() {
            std::fs::create_dir_all(&target)?;
            copy_folder(&child.path(), &target)?;
        } else {
            std::fs::copy(child.path(), &target)?;
        }
    }
    Ok(())
}

fn folder_size(folder: &Path) -> u64 {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|child| match child.file_type() {
            Ok(kind) if kind.is_dir() => folder_size(&child.path()),
            _ => child.metadata().map_or(0, |metadata| metadata.len()),
        })
        .sum()
}

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock after 1970").as_millis() as u64
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock after 1970").as_nanos();
    format!("{:x}{:x}", std::process::id(), nanos)
}

#[cfg(test)]
mod tests;
