#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod fast;
mod linux;

pub use linux::{current_platform, linux_platform};
#[cfg(any(feature = "wayland", feature = "x11"))]
pub use linux::{active_keyboard, alt_graph_down, current_key, set_active_keyboard, with_key_event, with_key_repeat};
