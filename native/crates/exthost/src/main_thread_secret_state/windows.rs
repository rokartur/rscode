//! The secrets in Windows Credential Manager with keytar's layout: a generic credential whose target is
//! `<service>/<account>`, user name the account and blob the UTF-8 secret.
//!
//! secrets.ts has no size limit, a blob holds 2560 bytes. The bytes of a longer secret lie in part credentials,
//! `<service>#<account>#<slot>.<index>`, which `accounts` does not list; the secret's own credential has an empty blob
//! and names them in its comment, `parts:<slot>.<count>`. A new value goes to the slot the old one does not use and
//! counts once the secret's own credential is written, so a write that fails leaves the old value.

use std::io::{Error, ErrorKind, Result};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_NOT_FOUND, FILETIME, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW,
};
use windows_sys::Win32::System::Threading::{CreateMutexExW, MUTEX_MODIFY_STATE, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject};

const MAX_BLOB: usize = CRED_MAX_CREDENTIAL_BLOB_SIZE as usize;
/// Milliseconds. A holder needs a few.
const LOCK_TIMEOUT: u32 = 5000;

pub fn get(service: &str, account: &str) -> Result<Option<String>> {
    let lock = Lock::new(service);
    let Some((mut secret, parts)) = read(&target(service, account))? else { return Ok(None) };
    if let Some(Parts { slot, count }) = parts {
        // Only here: another window may be replacing the parts, while one credential is always whole.
        let _lock = lock?;
        for index in 0..count {
            // secrets.ts `get`: a secret that no longer decrypts is no secret.
            let Some((part, _)) = read(&part_target(service, account, slot, index))? else { return Ok(None) };
            secret.extend(part);
        }
    }
    Ok(Some(String::from_utf8_lossy(&secret).into_owned()))
}

pub fn set(service: &str, account: &str, value: &str) -> Result<()> {
    let _lock = Lock::new(service)?;
    let target = target(service, account);
    if value.len() <= MAX_BLOB {
        write(&target, account, value.as_bytes(), None)?;
        // The value is stored: a part that stays is the next `set`'s or `delete`'s to remove.
        let _ = remove_parts(service, account, None);
        return Ok(());
    }
    let old = read(&target)?.and_then(|(_, parts)| parts).map(|parts| parts.slot);
    let slot = if old == Some(0) { 1 } else { 0 };
    // What an earlier write that failed left in the slot.
    remove_parts(service, account, old)?;
    let parts = value.as_bytes().chunks(MAX_BLOB);
    let comment = format!("parts:{slot}.{}", parts.len());
    let written = parts
        .enumerate()
        .try_for_each(|(index, part)| write(&part_target(service, account, slot, index), account, part, None))
        .and_then(|()| write(&target, account, &[], Some(&comment)));
    // As above, of the old value or of the one that failed.
    let _ = remove_parts(service, account, if written.is_ok() { Some(slot) } else { old });
    written
}

/// Whether a secret was there to delete.
pub fn delete(service: &str, account: &str) -> Result<bool> {
    let _lock = Lock::new(service)?;
    // The parts first: when one cannot be removed, the secret is still there for the next `delete`.
    remove_parts(service, account, None)?;
    remove(&target(service, account))
}

/// keytar's `findCredentials`: the user name of every credential whose target starts with `<service>/` (keytar's
/// filter `<service>*` also matches services that start with this one).
pub fn accounts(service: &str) -> Result<Vec<String>> {
    Ok(enumerate(&format!("{service}/*"))?.into_iter().map(|(_, account)| account).filter(|account| !account.is_empty()).collect())
}

/// The part credentials that a secret's own credential names in its comment.
struct Parts {
    slot: u8,
    count: usize,
}

impl Parts {
    fn parse(comment: &str) -> Option<Self> {
        let (slot, count) = comment.strip_prefix("parts:")?.split_once('.')?;
        Some(Parts { slot: slot.parse().ok()?, count: count.parse().ok()? })
    }
}

fn target(service: &str, account: &str) -> String {
    format!("{service}/{account}")
}

fn part_target(service: &str, account: &str, slot: u8, index: usize) -> String {
    format!("{service}#{account}#{slot}.{index}")
}

/// Removes the parts of a secret, those of the slot `keep` left out.
fn remove_parts(service: &str, account: &str, keep: Option<u8>) -> Result<()> {
    let keep = keep.map(|slot| format!("#{slot}."));
    for (target, _) in enumerate(&format!("{service}#{account}#*"))? {
        let kept = keep.as_ref().is_some_and(|slot| target.rfind('#').is_some_and(|start| target[start..].starts_with(slot)));
        if !kept {
            remove(&target)?;
        }
    }
    Ok(())
}

/// One window at a time reads or writes the secrets of a service, in this process or another: a named mutex. Without
/// it a write could remove the parts that another window has just stored.
struct Lock(HANDLE);

impl Lock {
    fn new(service: &str) -> Result<Self> {
        let name = wide(&format!("Local\\{service}"));
        // Not CreateMutexW, which asks for full access: an elevated RSCode's mutex gives the user's other processes less.
        // SAFETY: `name` is NUL-terminated UTF-16, alive for the call; null attributes are the default ones.
        let mutex = unsafe { CreateMutexExW(std::ptr::null(), name.as_ptr(), 0, SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE) };
        if mutex.is_null() {
            return Err(Error::last_os_error());
        }
        // SAFETY: `mutex` is the open handle CreateMutexExW returned.
        let error = match unsafe { WaitForSingleObject(mutex, LOCK_TIMEOUT) } {
            // Abandoned: the holder died, and this thread has the mutex.
            WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Lock(mutex)),
            WAIT_TIMEOUT => Error::new(ErrorKind::TimedOut, "another RSCode window keeps the secrets locked"),
            _ => Error::last_os_error(),
        };
        // SAFETY: open, and not used after this.
        unsafe { CloseHandle(mutex) };
        Err(error)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: `new` took the mutex on this thread, which a `Lock` never leaves: a raw pointer is not `Send`.
        unsafe { ReleaseMutex(self.0) };
        // SAFETY: open since `new`, and not used after this.
        unsafe { CloseHandle(self.0) };
    }
}

/// The blob of a credential and the parts its comment names.
fn read(target: &str) -> Result<Option<(Vec<u8>, Option<Parts>)>> {
    let target = wide(target);
    let mut credential = std::ptr::null_mut::<CREDENTIALW>();
    // SAFETY: `target` is NUL-terminated UTF-16; `credential` is a local the call fills.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
        return not_found_as(None);
    }
    // SAFETY: CredReadW succeeded, so `credential` points at a CREDENTIALW with a blob of the size it names.
    let secret = unsafe { blob(&*credential) };
    // SAFETY: the same CREDENTIALW, whose `Comment` is null or a NUL-terminated string.
    let comment = unsafe { from_wide((*credential).Comment) };
    // SAFETY: allocated by CredReadW and not used after this.
    unsafe { CredFree(credential.cast()) };
    Ok(Some((secret, Parts::parse(&comment))))
}

fn write(target: &str, account: &str, blob: &[u8], comment: Option<&str>) -> Result<()> {
    let mut target = wide(target);
    let mut user_name = wide(account);
    let mut comment = comment.map(wide);
    let credential = CREDENTIALW {
        Flags: 0,
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        Comment: comment.as_mut().map_or(std::ptr::null_mut(), |comment| comment.as_mut_ptr()),
        LastWritten: FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 },
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_ENTERPRISE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: std::ptr::null_mut(),
        UserName: user_name.as_mut_ptr(),
    };
    // SAFETY: the strings and the blob `credential` points at are alive for the call, which only reads them.
    match unsafe { CredWriteW(&credential, 0) } {
        0 => Err(Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Whether a credential was there to remove.
fn remove(target: &str) -> Result<bool> {
    let target = wide(target);
    // SAFETY: `target` is NUL-terminated UTF-16, alive for the call.
    match unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } {
        0 => not_found_as(false),
        _ => Ok(true),
    }
}

/// The target and the user name of every credential that `filter`, a target's start and `*`, matches.
fn enumerate(filter: &str) -> Result<Vec<(String, String)>> {
    let filter = wide(filter);
    let mut count = 0;
    let mut credentials = std::ptr::null_mut::<*mut CREDENTIALW>();
    // SAFETY: `filter` is NUL-terminated UTF-16; `count` and `credentials` are locals the call fills.
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut credentials) } == 0 {
        return not_found_as(Vec::new());
    }
    let mut found = Vec::new();
    // SAFETY: CredEnumerateW succeeded, so `credentials` is an array of `count` valid pointers, alive until CredFree below.
    for credential in unsafe { std::slice::from_raw_parts(credentials, count as usize) } {
        // SAFETY: each pointer of the array is a valid CREDENTIALW, its strings null or NUL-terminated UTF-16.
        found.push(unsafe { (from_wide((**credential).TargetName), from_wide((**credential).UserName)) });
    }
    // SAFETY: allocated by CredEnumerateW and not used after this.
    unsafe { CredFree(credentials.cast()) };
    Ok(found)
}

fn not_found_as<T>(value: T) -> Result<T> {
    let error = Error::last_os_error();
    match error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
        true => Ok(value),
        false => Err(error),
    }
}

unsafe fn blob(credential: &CREDENTIALW) -> Vec<u8> {
    if credential.CredentialBlobSize == 0 {
        return Vec::new();
    }
    // SAFETY: the caller passes a CREDENTIALW the system filled: `CredentialBlob` holds `CredentialBlobSize` bytes.
    unsafe { std::slice::from_raw_parts(credential.CredentialBlob, credential.CredentialBlobSize as usize) }.to_vec()
}

/// The empty string for null.
unsafe fn from_wide(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller passes a NUL-terminated string, read up to its NUL.
    let length = (0..).take_while(|&index| unsafe { *text.add(index) } != 0).count();
    // SAFETY: `length` units before the NUL were just read.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// For the tests that store secrets, one at a time: among many calls at once, from any process and for any service,
/// Credential Manager now and then misses a credential just written or returns one just removed.
#[cfg(test)]
pub(super) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ALONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Each test has a service name of its own, so the user's secrets are never touched.
#[cfg(test)]
mod tests {
    use windows_sys::Win32::Foundation::{GENERIC_EXECUTE, GENERIC_READ};
    use windows_sys::Win32::Security::{
        ACL, ACL_REVISION, AddAccessAllowedAce, CreateWellKnownSid, InitializeAcl, InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
        SetSecurityDescriptorDacl, WinWorldSid,
    };
    use windows_sys::Win32::System::Threading::CreateMutexW;

    use super::*;

    const ACCOUNT: &str = r#"{"extensionId":"pub.ext","key":"token"}"#;

    /// The `<slot>.<index>` of every part credential of a service.
    fn parts(service: &str) -> Vec<String> {
        let mut parts: Vec<String> = enumerate(&format!("{service}#*")).unwrap().iter().map(|(target, _)| target.rsplit('#').next().unwrap().to_owned()).collect();
        parts.sort();
        parts
    }

    #[test]
    fn a_failed_write_leaves_the_old_secret() {
        let _alone = alone();
        let service = format!("RSCode Test Failed Write {}", std::process::id());
        let (old, new) = ("a".repeat(6000), "b".repeat(3000));
        set(&service, ACCOUNT, &old).unwrap();
        assert_eq!(parts(&service), ["0.0", "0.1", "0.2"]);
        // A killed write: parts in the free slot, more than the next value has, and no credential that names them.
        for index in 0..4 {
            write(&part_target(&service, ACCOUNT, 1, index), ACCOUNT, b"stale", None).unwrap();
        }
        assert!(get(&service, ACCOUNT).unwrap() == Some(old));
        set(&service, ACCOUNT, &new).unwrap();
        assert!(get(&service, ACCOUNT).unwrap() == Some(new));
        assert_eq!(parts(&service), ["1.0", "1.1"], "the old value's parts and the stale ones are gone");
        set(&service, ACCOUNT, "short").unwrap();
        assert_eq!(get(&service, ACCOUNT).unwrap().as_deref(), Some("short"));
        assert_eq!(parts(&service), [""; 0]);
        assert!(delete(&service, ACCOUNT).unwrap());
    }

    #[test]
    fn a_secret_with_a_lost_part_is_no_secret() {
        let _alone = alone();
        let service = format!("RSCode Test Lost Part {}", std::process::id());
        set(&service, ACCOUNT, &"a".repeat(6000)).unwrap();
        assert!(remove(&part_target(&service, ACCOUNT, 0, 1)).unwrap());
        assert_eq!(get(&service, ACCOUNT).unwrap(), None);
        assert!(delete(&service, ACCOUNT).unwrap());
        assert_eq!(parts(&service), [""; 0]);
        assert!(!delete(&service, ACCOUNT).unwrap());
    }

    #[test]
    fn two_writers_leave_one_whole_secret() {
        let _alone = alone();
        let service = format!("RSCode Test Two Writers {}", std::process::id());
        let secrets = ["a".repeat(6000), "b".repeat(9000)];
        std::thread::scope(|scope| {
            for secret in &secrets {
                scope.spawn(|| {
                    for _ in 0..50 {
                        set(&service, ACCOUNT, secret).unwrap();
                        let stored = get(&service, ACCOUNT).unwrap().expect("a secret is there from the first write on");
                        assert!(secrets.contains(&stored), "a mix of both secrets, {} bytes", stored.len());
                    }
                });
            }
        });
        let stored = get(&service, ACCOUNT).unwrap().unwrap();
        assert_eq!(parts(&service).len(), stored.len().div_ceil(MAX_BLOB), "only the parts of the last value");
        assert!(delete(&service, ACCOUNT).unwrap());
        assert_eq!(parts(&service), [""; 0]);
    }

    #[test]
    fn without_the_lock_only_a_small_secret_is_read() {
        let _alone = alone();
        let service = format!("RSCode Test Locked {}", std::process::id());
        let secret = "a".repeat(6000);
        set(&service, ACCOUNT, &secret).unwrap();
        set(&service, "small", "short").unwrap();
        let lock = Lock::new(&service).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| assert_eq!(set(&service, ACCOUNT, "short").unwrap_err().kind(), ErrorKind::TimedOut));
            scope.spawn(|| assert_eq!(delete(&service, ACCOUNT).unwrap_err().kind(), ErrorKind::TimedOut));
            scope.spawn(|| assert_eq!(get(&service, ACCOUNT).unwrap_err().kind(), ErrorKind::TimedOut));
            scope.spawn(|| assert_eq!(get(&service, "small").unwrap().as_deref(), Some("short")));
        });
        drop(lock);
        assert!(get(&service, ACCOUNT).unwrap() == Some(secret));
        assert!(delete(&service, ACCOUNT).unwrap());
        assert!(delete(&service, "small").unwrap());
    }

    /// An elevated process's default access list has read and execute access for the user's session, full access only for
    /// administrators.
    #[test]
    fn the_mutex_of_an_elevated_window_is_no_obstacle() {
        let service = format!("RSCode Test Elevated {}", std::process::id());
        let name = wide(&format!("Local\\{service}"));
        let (mut sid, mut sid_size) = ([0_u32; 17], 68);
        let mut acl = [0_u32; 32];
        let mut descriptor = SECURITY_DESCRIPTOR::default();
        let descriptor_pointer = (&raw mut descriptor).cast();
        let attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor_pointer, bInheritHandle: 0 };
        // SAFETY: every pointer is to a local that outlives the calls, aligned and of the size passed; `name` is NUL-terminated.
        let elevated = unsafe {
            assert_ne!(CreateWellKnownSid(WinWorldSid, std::ptr::null_mut(), sid.as_mut_ptr().cast(), &mut sid_size), 0);
            assert_ne!(InitializeAcl(acl.as_mut_ptr().cast::<ACL>(), size_of_val(&acl) as u32, ACL_REVISION), 0);
            assert_ne!(AddAccessAllowedAce(acl.as_mut_ptr().cast(), ACL_REVISION, GENERIC_READ | GENERIC_EXECUTE, sid.as_mut_ptr().cast()), 0);
            assert_ne!(InitializeSecurityDescriptor(descriptor_pointer, 1), 0);
            assert_ne!(SetSecurityDescriptorDacl(descriptor_pointer, 1, acl.as_ptr().cast(), 0), 0);
            CreateMutexW(&attributes, 0, name.as_ptr())
        };
        assert!(!elevated.is_null());
        drop(Lock::new(&service).unwrap());
        // SAFETY: open since CreateMutexW, and not used after this.
        unsafe { CloseHandle(elevated) };
    }
}
