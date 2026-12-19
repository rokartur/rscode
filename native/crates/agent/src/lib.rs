//! Provider and session primitives shared by the Agents window and sidebar.
//! No UI dependencies: callers drive I/O off the GPUI thread.
#![forbid(unsafe_code)]

pub mod activity;
pub mod agent_layout;
pub mod rail_names;
mod proposal;
pub mod pulse;
pub mod archive;
pub mod bing_rss;
pub mod inline_markup;
pub mod session_filter;
pub mod checkpoint;
pub mod code_tokens;
pub mod implementation;
pub mod markdown_blocks;
pub mod context;
pub mod context_summary;
pub mod delegation;
pub mod draft_store;
pub mod git_status;
pub mod model_catalog;
pub mod models;
pub mod patch_preview;
pub mod provider;
pub mod rollback_plan;
pub mod mcp;
pub mod runner;
pub mod policy;
pub mod scheduler;
pub mod search;
pub mod searxng;
pub mod session;
pub mod session_actions;
pub mod session_index;
pub mod session_title;
pub mod settings;
pub mod stream;
pub mod terminal_capture;
pub mod terminal_display;
pub mod tool_history;
pub mod tools;
pub mod transport;
pub mod turn;
pub mod turn_recovery;
pub mod web;
mod workspace_search;
