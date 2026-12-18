//! `add_recent_document` on Linux: the freedesktop desktop bookmark file (`$XDG_DATA_HOME/recently-used.xbel`) that
//! GTK's `GtkRecentManager` and KDE read and write, so a dock or a launcher can list the documents and folders an
//! application opened, also while it is not running. A bookmark of another application is kept as it is: an entry
//! changes in place, and the file is replaced through a temporary one.

use std::{
    fs,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result};

const FILE_NAME: &str = "recently-used.xbel";

/// One write at a time: two threads reading the same file would lose one of the entries.
static WRITE: Mutex<()> = Mutex::new(());

/// Records `path` as opened now by this application, off the calling thread.
pub(crate) fn add(path: &Path) {
    let Some(file) = file() else { return };
    let path = path.to_path_buf();
    let (name, exec) = application();
    std::thread::Builder::new()
        .name("recent-documents".into())
        .spawn(move || {
            let _guard = WRITE.lock().unwrap_or_else(|error| error.into_inner());
            if let Err(error) = add_to_file(&file, &path, &name, &exec, &timestamp(SystemTime::now())) {
                log::warn!("recent documents: {error:#}");
            }
        })
        .ok();
}

/// `$XDG_DATA_HOME/recently-used.xbel`, `~/.local/share` when unset.
fn file() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))?;
    Some(data.join(FILE_NAME))
}

/// GTK's `g_get_application_name` and `'<program> %u'`: the executable's file name, and its path.
fn application() -> (String, String) {
    let exe = std::env::current_exe().ok();
    let name = exe
        .as_ref()
        .and_then(|exe| exe.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "gpui".into());
    let program = exe.map(|exe| exe.to_string_lossy().into_owned()).unwrap_or_else(|| name.clone());
    (name, format!("'{program} %u'"))
}

fn add_to_file(file: &Path, path: &Path, name: &str, exec: &str, now: &str) -> Result<()> {
    let old = match fs::read_to_string(file) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("reading {}", file.display())),
    };
    let new = updated(&old, &href(path), &mime_type(path), name, exec, now);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let temporary = file.with_extension(format!("xbel.{}", std::process::id()));
    let mut out = fs::File::create(&temporary).with_context(|| format!("creating {}", temporary.display()))?;
    out.write_all(new.as_bytes()).and_then(|()| out.sync_all()).with_context(|| format!("writing {}", temporary.display()))?;
    fs::rename(&temporary, file).with_context(|| format!("replacing {}", file.display()))
}

/// The file with `href` opened now by `name`: its bookmark updated, or a new one at the end.
fn updated(old: &str, href: &str, mime: &str, name: &str, exec: &str, now: &str) -> String {
    let start = format!("<bookmark href=\"{}\"", escape(href));
    if let Some(at) = old.find(&start) {
        if let Some(updated) = update_bookmark(old, at, name, exec, now) {
            return updated;
        }
        // A bookmark this cannot edit: drop it for a new one.
        let end = old[at..].find("</bookmark>").map(|end| at + end + "</bookmark>".len()).unwrap_or(old.len());
        let mut without = String::with_capacity(old.len());
        without.push_str(old[..at].trim_end_matches([' ', '\t']));
        without.push_str(old[end..].trim_start_matches(['\r', '\n']));
        return updated(&without, href, mime, name, exec, now);
    }
    let bookmark = bookmark(href, mime, name, exec, now);
    match old.rfind("</xbel>") {
        Some(end) => format!("{}{bookmark}{}", &old[..end], &old[end..]),
        None => format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xbel version=\"1.0\"\n      \
             xmlns:bookmark=\"http://www.freedesktop.org/standards/desktop-bookmarks\"\n      \
             xmlns:mime=\"http://www.freedesktop.org/standards/shared-mime-info\"\n>\n{bookmark}</xbel>\n"
        ),
    }
}

/// The bookmark at `at` with `modified` and `visited` now and this application's entry counted once more; `None`
/// when it has no `<bookmark:applications>` to put the entry in.
fn update_bookmark(old: &str, at: usize, name: &str, exec: &str, now: &str) -> Option<String> {
    let tag_end = at + old[at..].find('>')?;
    let end = at + old[at..].find("</bookmark>")?;
    if old[..tag_end].ends_with('/') {
        return None;
    }
    let tag = set_attribute(&set_attribute(&old[at..tag_end], "modified", now), "visited", now);
    let body = &old[tag_end..end];
    let own = format!("<bookmark:application name=\"{}\"", escape(name));
    let body = if let Some(app_at) = body.find(&own) {
        let app_end = app_at + body[app_at..].find("/>")? + 2;
        let count = attribute(&body[app_at..app_end], "count").and_then(|count| count.parse::<u64>().ok()).unwrap_or(0);
        format!("{}{}{}", &body[..app_at], application_element(name, exec, now, count + 1), &body[app_end..])
    } else {
        let close = body.find("</bookmark:applications>")?;
        format!("{}\n          {}\n        {}", body[..close].trim_end(), application_element(name, exec, now, 1), &body[close..])
    };
    Some(format!("{}{tag}{body}{}", &old[..at], &old[end..]))
}

fn bookmark(href: &str, mime: &str, name: &str, exec: &str, now: &str) -> String {
    format!(
        "  <bookmark href=\"{href}\" added=\"{now}\" modified=\"{now}\" visited=\"{now}\">\n    <info>\n      \
         <metadata owner=\"http://freedesktop.org\">\n        <mime:mime-type type=\"{mime}\"/>\n        \
         <bookmark:applications>\n          {application}\n        </bookmark:applications>\n      </metadata>\n    \
         </info>\n  </bookmark>\n",
        href = escape(href),
        mime = escape(mime),
        application = application_element(name, exec, now, 1),
    )
}

fn application_element(name: &str, exec: &str, now: &str, count: u64) -> String {
    format!(
        "<bookmark:application name=\"{}\" exec=\"{}\" modified=\"{now}\" count=\"{count}\"/>",
        escape(name),
        escape(exec)
    )
}

/// `tag` with `name="value"`, added at its end when it has none.
fn set_attribute(tag: &str, name: &str, value: &str) -> String {
    let key = format!(" {name}=\"");
    match tag.find(&key) {
        Some(at) => {
            let from = at + key.len();
            let to = tag[from..].find('"').map_or(tag.len(), |end| from + end);
            format!("{}{}{}", &tag[..from], escape(value), &tag[to..])
        }
        None => format!("{tag} {name}=\"{}\"", escape(value)),
    }
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let from = tag.find(&key)? + key.len();
    Some(&tag[from..from + tag[from..].find('"')?])
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// `g_filename_to_uri`: `file://` and the path with every byte but the unreserved ones and `/` percent-encoded.
fn href(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/!$&'()*+,;=:@".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

fn mime_type(path: &Path) -> String {
    if path.is_dir() {
        return "inode/directory".into();
    }
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("code-workspace") => "application/x-code-workspace".into(),
        _ => "application/octet-stream".into(),
    }
}

/// `2026-12-15T10:00:00.000000Z`, as GTK writes it.
fn timestamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs() as i64;
    let (days, of_day) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:06}Z",
        of_day / 3_600,
        of_day % 3_600 / 60,
        of_day % 60,
        since.subsec_micros()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-15T10:00:00.000000Z";
    const LATER: &str = "2026-12-16T10:00:00.000000Z";

    #[test]
    fn a_new_file_holds_the_bookmark() {
        let file = updated("", "file:///home/u/a&b", "inode/directory", "rscode", "'/opt/rscode %u'", NOW);
        assert!(file.starts_with("<?xml"));
        assert!(file.contains("<bookmark href=\"file:///home/u/a&amp;b\" added=\"2026-12-15T10:00:00.000000Z\""));
        assert!(file.contains("<mime:mime-type type=\"inode/directory\"/>"));
        assert!(file.contains("name=\"rscode\" exec=\"&apos;/opt/rscode %u&apos;\""));
        assert!(file.trim_end().ends_with("</xbel>"));
    }

    #[test]
    fn opening_again_updates_the_bookmark_in_place_and_keeps_the_others() {
        let first = updated("", "file:///a", "inode/directory", "rscode", "'rscode %u'", NOW);
        let with_other = updated(&first, "file:///b", "text/plain", "gedit", "'gedit %u'", NOW);
        let again = updated(&with_other, "file:///a", "inode/directory", "rscode", "'rscode %u'", LATER);
        assert_eq!(again.matches("<bookmark href=").count(), 2);
        assert!(again.contains("href=\"file:///a\" added=\"2026-12-15T10:00:00.000000Z\" modified=\"2026-12-16T10:00:00.000000Z\" visited=\"2026-12-16T10:00:00.000000Z\""));
        assert!(again.contains("modified=\"2026-12-16T10:00:00.000000Z\" count=\"2\"/>"));
        assert!(again.contains("name=\"gedit\""));
    }

    #[test]
    fn another_applications_bookmark_gains_this_one() {
        let gedit = updated("", "file:///a", "inode/directory", "nautilus", "'nautilus %u'", NOW);
        let both = updated(&gedit, "file:///a", "inode/directory", "rscode", "'rscode %u'", LATER);
        assert_eq!(both.matches("<bookmark href=").count(), 1);
        assert!(both.contains("name=\"nautilus\""));
        assert!(both.contains("name=\"rscode\" exec=\"&apos;rscode %u&apos;\" modified=\"2026-12-16T10:00:00.000000Z\" count=\"1\"/>"));
        assert!(both.contains("</bookmark:applications>"));
    }

    #[test]
    fn paths_are_file_uris() {
        assert_eq!(href(Path::new("/home/u/my dir/ñ")), "file:///home/u/my%20dir/%C3%B1");
    }

    #[test]
    fn timestamps_are_utc() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000000Z");
        assert_eq!(timestamp(UNIX_EPOCH + std::time::Duration::from_secs(1_765_792_800)), "2025-12-15T10:00:00.000000Z");
    }
}
