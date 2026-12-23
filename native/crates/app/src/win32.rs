//! Win32 calls on GPUI's windows.

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Security::Cryptography::{CERT_CONTEXT, CertCloseStore, CertEnumCertificatesInStore, CertOpenSystemStoreW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
};

/// The HWND of a GPUI window; none on GPUI's test platform.
fn hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

/// Whether the Win32 window is minimized (`IsIconic`).
pub fn is_minimized(window: &Window) -> bool {
    // SAFETY: a live window's HWND.
    hwnd(window).is_some_and(|hwnd| unsafe { IsIconic(hwnd) } != 0)
}

/// DER-encoded certificates from the Windows `ROOT` and `CA` system stores for TLS proxy verification.
pub fn system_root_certificates_der() -> Vec<Vec<u8>> {
    let mut certs = Vec::new();
    for store_name in ["ROOT", "CA"] {
        let wide: Vec<u16> = store_name.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated UTF-16; `CertOpenSystemStoreW` returns a store handle closed below.
        let store = unsafe { CertOpenSystemStoreW(0, wide.as_ptr()) };
        if store.is_null() {
            continue;
        }
        let mut prev: *const CERT_CONTEXT = std::ptr::null();
        loop {
            // SAFETY: `store` is open and `prev` is null or the previous context returned by this loop.
            let ctx = unsafe { CertEnumCertificatesInStore(store, prev) };
            if ctx.is_null() {
                break;
            }
            // SAFETY: `ctx` is non-null; `pbCertEncoded` is valid for `cbCertEncoded` bytes while `ctx` is alive.
            let der = unsafe {
                let record = &*ctx;
                if !record.pbCertEncoded.is_null() && record.cbCertEncoded > 0 {
                    Some(std::slice::from_raw_parts(record.pbCertEncoded, record.cbCertEncoded as usize).to_vec())
                } else {
                    None
                }
            };
            if let Some(der) = der {
                certs.push(der);
            }
            prev = ctx;
        }
        // SAFETY: `store` is a valid handle opened above and closed once.
        unsafe { CertCloseStore(store, 0) };
    }
    certs
}

/// Chromium's HWNDMessageHandler `SetAlwaysOnTop` reads it back from the extended style.
pub fn is_always_on_top(window: &Window) -> bool {
    // SAFETY: a live window's HWND.
    hwnd(window).is_some_and(|hwnd| unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST != 0)
}

pub fn set_always_on_top(window: &Window, on_top: bool) {
    let hwnd = hwnd(window).expect("Windows windows are Win32 windows");
    let after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
    // SAFETY: a live window's HWND; only the z-order changes.
    unsafe { SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_root_store_yields_der_certificates() {
        let certs = super::system_root_certificates_der();
        assert!(!certs.is_empty());
        assert!(certs.iter().all(|der| der.first() == Some(&0x30)));
    }
}
