//! The client side of a remote (REH) connection: ipc.ts channels over the server's protocol. No GPUI, no app: the app
//! owns a connection per remote window and runs it on threads of its own (port/notes.md "Remote (proposal)").

#![forbid(unsafe_code)]

pub mod cancellation;
pub mod clock;
pub mod connection;
pub mod environment;
pub mod ipc;
pub mod protocol;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
