//! The wasm side of tree-sitter: one wasmtime engine for the process, created on first use, with its compiled
//! modules cached on disk; grammars load into it, and every parser gets a store of its own.

use std::fmt;
use std::path::PathBuf;
use std::sync::OnceLock;

use tree_sitter::wasmtime::{Cache, CacheConfig, Config, Engine};
use tree_sitter::{Language, LanguageError, Parser, QueryError, WasmError, WasmStore};

static MODULE_CACHE_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static ENGINE: OnceLock<(Engine, Option<Cache>)> = OnceLock::new();

#[derive(Debug)]
pub enum Error {
    Wasm(WasmError),
    Language(LanguageError),
    Query(QueryError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Wasm(error) => write!(f, "{error}"),
            Error::Language(error) => write!(f, "{error}"),
            Error::Query(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<WasmError> for Error {
    fn from(error: WasmError) -> Self {
        Error::Wasm(error)
    }
}

impl From<LanguageError> for Error {
    fn from(error: LanguageError) -> Self {
        Error::Language(error)
    }
}

impl From<QueryError> for Error {
    fn from(error: QueryError) -> Self {
        Error::Query(error)
    }
}

/// Where the engine keeps compiled modules. Takes effect only before the engine exists; returns whether it did.
pub fn set_module_cache_directory(directory: PathBuf) -> bool {
    ENGINE.get().is_none() && MODULE_CACHE_DIRECTORY.set(directory).is_ok()
}

/// The process's engine. Without a cache directory, or when the cache cannot start, it compiles every time.
pub fn engine() -> &'static Engine {
    &engine_and_cache().0
}

fn engine_and_cache() -> &'static (Engine, Option<Cache>) {
    ENGINE.get_or_init(|| {
        let cache = MODULE_CACHE_DIRECTORY.get().and_then(|directory| {
            let mut cache_config = CacheConfig::new();
            cache_config.with_directory(directory);
            Cache::new(cache_config).ok()
        });
        let mut config = Config::new();
        config.cache(cache.clone());
        match Engine::new(&config) {
            Ok(engine) => (engine, cache),
            Err(_) => (Engine::default(), None),
        }
    })
}

/// Cache hits and misses of the engine's module cache since it started, `None` without a cache.
pub fn module_cache_stats() -> Option<(usize, usize)> {
    engine_and_cache()
        .1
        .as_ref()
        .map(|cache| (cache.cache_hits(), cache.cache_misses()))
}

/// Compiles a grammar's wasm module (a tree-sitter CLI build, with its `dylink.0` section) into a language.
/// The language is not tied to the store that loaded it: every parser instantiates it in its own store.
pub fn load_language(name: &str, wasm: &[u8]) -> Result<Language, Error> {
    let mut store = WasmStore::new(engine())?;
    Ok(store.load_language(name, wasm)?)
}

/// A parser with its own wasm store, so it can run wasm languages on any one thread at a time.
pub fn create_parser() -> Result<Parser, Error> {
    let mut parser = Parser::new();
    parser.set_wasm_store(WasmStore::new(engine())?)?;
    Ok(parser)
}
