//! Provider and session primitives shared by the Agents window and sidebar.
//! No UI dependencies: callers drive I/O off the GPUI thread.
#![forbid(unsafe_code)]

pub mod context;
pub mod provider;
pub mod search;
pub mod session;
pub mod stream;
pub mod transport;
pub mod turn;
