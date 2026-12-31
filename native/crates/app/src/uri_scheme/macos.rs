//! LaunchServices registration for an installed `.app` bundle, following GPUI's `register_url_scheme`.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use block2::RcBlock;
use futures::channel::oneshot;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSError, NSString, NSURL};
use serde_json::Value;

use super::Registration;

pub(super) fn previous(scheme: &str, saved: Option<Registration>) -> oneshot::Receiver<Result<Value, String>> {
    let application = match current_application() {
        Ok(application) => application,
        Err(error) => return completed(Err(error)),
    };
    let current = handler_for_scheme(scheme);
    let current_is_ours = current.as_deref().is_some_and(|handler| same_application(handler, &application));
    completed(Ok(selected_previous(current_is_ours, saved.map(|registration| registration.previous), current)))
}

pub(super) fn attach(scheme: &str) -> oneshot::Receiver<Result<(), String>> {
    let application = match current_application() {
        Ok(application) => application,
        Err(error) => return completed(Err(error)),
    };
    let current = handler_for_scheme(scheme);
    if current.as_deref().is_some_and(|handler| same_application(handler, &application)) {
        return completed(Ok(()));
    }
    if let Err(error) = declares_scheme(&application, scheme) {
        return completed(Err(error));
    }
    set_handler(&application, scheme, ())
}

pub(super) fn detach(scheme: &str, saved: Registration) -> oneshot::Receiver<Result<(), String>> {
    let application = match current_application() {
        Ok(application) => application,
        Err(error) => return completed(Err(error)),
    };
    if !handler_for_scheme(scheme).as_deref().is_some_and(|handler| same_application(handler, &application)) {
        return completed(Ok(()));
    }
    let previous = match restoration_target(&saved.previous, Path::is_dir, |path| declares_scheme(path, scheme)) {
        Some(Ok(path)) => path,
        Some(Err(message)) => {
            eprintln!("[uriScheme] {message}");
            return completed(Ok(()));
        }
        None => return completed(Ok(())),
    };
    set_handler(&previous, scheme, ())
}

fn selected_previous(current_is_ours: bool, previous: Option<Value>, current: Option<PathBuf>) -> Value {
    if current_is_ours {
        previous.unwrap_or(Value::Null)
    } else {
        current.map_or(Value::Null, |path| Value::String(path.to_string_lossy().into_owned()))
    }
}

fn restoration_target(
    previous: &Value,
    is_directory: impl Fn(&Path) -> bool,
    declares: impl Fn(&Path) -> Result<(), String>,
) -> Option<Result<PathBuf, String>> {
    let previous = Path::new(previous.as_str()?);
    if !is_directory(previous) {
        return Some(Err(format!("the previous application {} is no longer installed", previous.display())));
    }
    if let Err(error) = declares(previous) {
        return Some(Err(format!("the previous application cannot reopen the scheme: {error}")));
    }
    Some(Ok(previous.to_path_buf()))
}

fn current_application() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    executable
        .ancestors()
        .find(|path| path.extension().is_some_and(|extension| extension == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| "macOS can only register URI schemes from an installed .app bundle".to_owned())
}

fn handler_for_scheme(scheme: &str) -> Option<PathBuf> {
    let probe = NSURL::URLWithString(&NSString::from_str(&format!("{scheme}://")))?;
    let application = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&probe)?;
    application.path().map(|path| PathBuf::from(path.to_string()))
}

fn declares_scheme(application: &Path, scheme: &str) -> Result<(), String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&application.to_string_lossy()));
    let Some(bundle) = NSBundle::bundleWithURL(&url) else {
        return Err(format!("{} has no readable Info.plist", application.display()));
    };
    let Some(types) = bundle.objectForInfoDictionaryKey(&NSString::from_str("CFBundleURLTypes")) else {
        return Err(format!("the app bundle does not declare the {scheme} URL scheme"));
    };
    let Ok(types) = types.downcast::<NSArray>() else {
        return Err(format!("the app bundle does not declare the {scheme} URL scheme"));
    };
    let schemes_key = NSString::from_str("CFBundleURLSchemes");
    for index in 0..types.count() {
        let Ok(entry) = types.objectAtIndex(index).downcast::<NSDictionary>() else { continue };
        let Some(schemes) = entry.objectForKey(&schemes_key) else { continue };
        let Ok(schemes) = schemes.downcast::<NSArray>() else { continue };
        for index in 0..schemes.count() {
            if schemes.objectAtIndex(index).downcast::<NSString>().is_ok_and(|declared| declared.to_string().eq_ignore_ascii_case(scheme)) {
                return Ok(());
            }
        }
    }
    Err(format!("the app bundle does not declare the {scheme} URL scheme"))
}

fn set_handler<T: Send + 'static>(application: &Path, scheme: &str, success: T) -> oneshot::Receiver<Result<T, String>> {
    let application = NSURL::fileURLWithPath(&NSString::from_str(&application.to_string_lossy()));
    let (sender, receiver) = oneshot::channel();
    let failed_scheme = scheme.to_owned();
    let sender = Cell::new(Some(sender));
    let success = Cell::new(Some(success));
    let completion = RcBlock::new(move |error: *mut NSError| {
        let success = success.take().expect("LaunchServices invokes a completion handler once");
        let sender = sender.take().expect("LaunchServices invokes a completion handler once");
        if error.is_null() {
            let _ = sender.send(Ok(success));
        } else {
            let _ = sender.send(Err(format!("macOS rejected registration for {failed_scheme}")));
        }
    });
    NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
        &application,
        &NSString::from_str(scheme),
        Some(&completion),
    );
    receiver
}

fn completed<T>(result: T) -> oneshot::Receiver<T> {
    let (sender, receiver) = oneshot::channel();
    let _ = sender.send(result);
    receiver
}

fn same_application(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_macos_registration_keeps_the_saved_previous_handler() {
        assert_eq!(selected_previous(true, Some(Value::String("/Applications/Visual Studio Code.app".into())), Some(PathBuf::from("/Applications/RSCode.app"))), Value::String("/Applications/Visual Studio Code.app".into()));
        assert_eq!(selected_previous(false, Some(Value::String("/Applications/Visual Studio Code.app".into())), Some(PathBuf::from("/Applications/Other.app"))), Value::String("/Applications/Other.app".into()));
        assert_eq!(selected_previous(false, None, None), Value::Null);
    }

    #[test]
    fn a_macos_previous_application_is_restored_only_when_it_can_handle_the_scheme() {
        let path = Value::String("/Applications/Previous.app".into());
        assert_eq!(restoration_target(&path, |_| true, |_| Ok(())), Some(Ok(PathBuf::from("/Applications/Previous.app"))));
        assert!(matches!(restoration_target(&path, |_| false, |_| Ok(())), Some(Err(message)) if message.contains("no longer installed")));
        assert!(matches!(restoration_target(&path, |_| true, |_| Err("not declared".into())), Some(Err(message)) if message.contains("cannot reopen")));
        assert_eq!(restoration_target(&Value::Null, |_| true, |_| Ok(())), None);
    }

    #[test]
    fn reads_the_url_schemes_declared_by_the_bundle() {
        let application = std::env::temp_dir().join(format!("rscode-uri-scheme-{}.app", std::process::id()));
        let contents = application.join("Contents");
        let _ = std::fs::remove_dir_all(&application);
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLSchemes</key>
            <array>
                <string>rscode</string>
                <string>vscode</string>
            </array>
        </dict>
    </array>
</dict>
</plist>
"#,
        )
        .unwrap();
        assert!(declares_scheme(&application, "rscode").is_ok());
        assert!(declares_scheme(&application, "vscode").is_ok());
        assert!(declares_scheme(&application, "cursor").is_err());
        std::fs::remove_dir_all(application).unwrap();
    }
}
