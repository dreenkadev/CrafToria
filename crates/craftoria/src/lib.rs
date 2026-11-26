//! Craftoria Rust backend modular monolith (`crates/craftoria`).
//!
//! This branch (`db-agent-b`) owns **Category B: Memory System (`B1`–`B6`)** alongside
//! shared foundation contracts (`core`, `storage`, `events`, `security`, and `api::memory`)
//! required for standalone compilation, testing, and integration with Category A.

pub mod api;
pub mod core;
pub mod events;
pub mod memory;
pub mod security;
pub mod storage;
