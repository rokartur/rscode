//! nativeHostMainService.ts `isAdmin`: whether this process runs elevated on Windows (`native-is-elevated`) or as
//! root elsewhere (`process.getuid() === 0`). window.ts `handleWarnings` marks the window title with it.

/// native-is-elevated on Windows: the process token is a member of the built-in Administrators group, which under UAC
/// holds only for an elevated process (a filtered token has the group as deny-only).
#[cfg(target_os = "windows")]
pub fn is_admin() -> bool {
    use windows_sys::Win32::Security::{AllocateAndInitializeSid, CheckTokenMembership, FreeSid, PSID, SECURITY_NT_AUTHORITY};
    use windows_sys::Win32::System::SystemServices::{DOMAIN_ALIAS_RID_ADMINS, SECURITY_BUILTIN_DOMAIN_RID};
    let mut administrators: PSID = std::ptr::null_mut();
    // SAFETY: the authority is a constant and `administrators` a local out pointer; the SID it receives is freed once below.
    let allocated = unsafe { AllocateAndInitializeSid(&SECURITY_NT_AUTHORITY, 2, SECURITY_BUILTIN_DOMAIN_RID as u32, DOMAIN_ALIAS_RID_ADMINS as u32, 0, 0, 0, 0, 0, 0, &mut administrators) };
    if allocated == 0 {
        return false;
    }
    let mut member = 0;
    // SAFETY: a null token checks this thread's token; the SID is the one allocated above and `member` is a local.
    let checked = unsafe { CheckTokenMembership(std::ptr::null_mut(), administrators, &mut member) };
    // SAFETY: the SID came from AllocateAndInitializeSid and is not used after this call.
    unsafe { FreeSid(administrators) };
    checked != 0 && member != 0
}

/// nativeHostMainService.ts off Windows: `process.getuid?.() === 0`.
#[cfg(unix)]
pub fn is_admin() -> bool {
    // SAFETY: getuid takes no arguments, reads no memory of the caller and cannot fail.
    unsafe { libc::getuid() == 0 }
}

#[cfg(test)]
mod tests {
    /// The process's elevation, read without the port's code: .NET's `WindowsPrincipal.IsInRole` on Windows, `id -u`
    /// elsewhere.
    #[test]
    fn is_admin_agrees_with_the_system() {
        #[cfg(target_os = "windows")]
        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)"])
            .output()
            .unwrap();
        #[cfg(unix)]
        let output = std::process::Command::new("id").arg("-u").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let answer = String::from_utf8(output.stdout).unwrap();
        let expected = match answer.trim() {
            "True" | "0" => true,
            "False" => false,
            id => id.parse::<u32>().map(|_| false).expect("a user id"),
        };
        assert_eq!(super::is_admin(), expected, "system answer {answer:?}");
    }
}
