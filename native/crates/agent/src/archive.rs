use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
const MAX: usize = 128;
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn err(kind: io::ErrorKind, msg: &'static str) -> io::Error { io::Error::new(kind, msg) }
fn marker(root: &Path, id: &str) -> PathBuf { root.join(format!(".{id}.archived")) }
fn root_ok(root: &Path) -> io::Result<()> {
    let md = fs::symlink_metadata(root)?;
    if md.file_type().is_dir() { Ok(()) } else { Err(err(io::ErrorKind::InvalidInput, "root not a directory")) }
}
pub fn set(root: &Path, id: &str, archived: bool) -> io::Result<()> {
    if !valid_id(id) { return Err(err(io::ErrorKind::InvalidInput, "invalid id")); }
    root_ok(root)?;
    let path = marker(root, id);
    if archived {
        match fs::symlink_metadata(&path) {
            Ok(md) if md.file_type().is_file() => return Ok(()),
            Ok(_) => return Err(err(io::ErrorKind::InvalidData, "invalid marker type")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut o = OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        o.mode(0o600);
        let f = match o.open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let md = fs::symlink_metadata(&path)?;
                return if md.file_type().is_file() { Ok(()) } else { Err(err(io::ErrorKind::InvalidData, "invalid marker type")) };
            }
            Err(e) => return Err(e),
        };
        #[cfg(unix)]
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.sync_all()?;
        Ok(())
    } else {
        match fs::symlink_metadata(&path) {
            Ok(md) if md.file_type().is_file() => {}
            Ok(_) => return Err(err(io::ErrorKind::InvalidData, "invalid marker type")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}
pub fn contains(root: &Path, id: &str) -> bool {
    if !valid_id(id) || root_ok(root).is_err() { return false; }
    match fs::symlink_metadata(marker(root, id)) {
        Ok(md) => md.file_type().is_file(),
        Err(_) => false,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static N: AtomicU64 = AtomicU64::new(0);
    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Self {
            let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let p = std::env::temp_dir().join(format!("arch-{}-{}-{}", std::process::id(), t, N.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&p).unwrap();
            Tmp(p)
        }
    }
    impl Drop for Tmp { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    #[test]
    fn roundtrip_and_mode() {
        let d = Tmp::new();
        assert!(!contains(&d.0, "s-1"));
        set(&d.0, "s-1", true).unwrap();
        assert!(contains(&d.0, "s-1"));
        set(&d.0, "s-1", true).unwrap();
        let md = fs::symlink_metadata(d.0.join(".s-1.archived")).unwrap();
        assert!(md.file_type().is_file() && md.len() == 0);
        #[cfg(unix)]
        assert_eq!(md.permissions().mode() & 0o777, 0o600);
        set(&d.0, "s-1", false).unwrap();
        assert!(!contains(&d.0, "s-1"));
        set(&d.0, "s-1", false).unwrap();
    }
    #[test]
    fn ids() {
        let d = Tmp::new();
        let long = "a".repeat(129);
        for bad in ["", "a/b", "a.b", "a b", long.as_str()] {
            assert!(set(&d.0, bad, true).is_err());
            assert!(!contains(&d.0, bad));
        }
        assert!(set(&d.0, "A-z_0", true).is_ok() && contains(&d.0, "A-z_0"));
    }
    #[test]
    fn bad_marker_types() {
        let d = Tmp::new();
        fs::create_dir(d.0.join(".dir.archived")).unwrap();
        assert!(!contains(&d.0, "dir"));
        assert!(set(&d.0, "dir", true).is_err() && set(&d.0, "dir", false).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let target = d.0.join("target");
            fs::write(&target, b"x").unwrap();
            symlink(&target, d.0.join(".sym.archived")).unwrap();
            assert!(!contains(&d.0, "sym"));
            assert!(set(&d.0, "sym", true).is_err() && set(&d.0, "sym", false).is_err());
            assert_eq!(fs::read(&target).unwrap(), b"x");
        }
    }
    #[test]
    fn invalid_root() {
        let d = Tmp::new();
        let f = d.0.join("f");
        fs::write(&f, b"x").unwrap();
        assert!(set(&f, "s", true).is_err() && !contains(&f, "s"));
        assert!(set(&d.0.join("missing"), "s", true).is_err());
    }
}
