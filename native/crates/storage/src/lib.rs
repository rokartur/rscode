//! base/parts/storage/node/storage.ts: `SQLiteStorageDatabase` with the `Storage` cache in front of it, the
//! `state.vscdb` files of the global and workspace storage scopes. Writes go to disk on every change, where
//! upstream batches them for 100 ms; the cache is the source of truth and rebuilds a database that broke at runtime.

#![forbid(unsafe_code)]

pub mod profiles;
pub mod state;

#[cfg(target_family = "wasm")]
mod memory;
#[cfg(not(target_family = "wasm"))]
mod sqlite;

#[cfg(target_family = "wasm")]
pub use memory::{Storage, read_item};
#[cfg(not(target_family = "wasm"))]
pub use sqlite::{Storage, read_item};
