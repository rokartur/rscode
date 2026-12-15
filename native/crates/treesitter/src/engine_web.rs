//! The engine in the browser: wasmtime does not run inside a page, so no grammar loads and tokenization falls
//! back to TextMate. shortcut: the page's own WebAssembly could instantiate the grammars.

use std::fmt;
use std::path::PathBuf;

use tree_sitter::{Language, LanguageError, Parser, QueryError};

#[derive(Debug)]
pub enum Error {
    Unsupported,
    Language(LanguageError),
    Query(QueryError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Unsupported => write!(f, "tree-sitter grammars do not load in the browser"),
            Error::Language(error) => write!(f, "{error}"),
            Error::Query(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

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

pub fn set_module_cache_directory(_directory: PathBuf) -> bool {
    false
}

pub fn load_language(_name: &str, _wasm: &[u8]) -> Result<Language, Error> {
    Err(Error::Unsupported)
}

pub(crate) fn take_parser(language: &Language) -> Result<Parser, Error> {
    let mut parser = Parser::new();
    parser.set_language(language)?;
    Ok(parser)
}

pub(crate) fn release_parser(_parser: Parser) {}
