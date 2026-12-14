//! Codex runtime bridge: `codex app-server` over stdio JSON-RPC.
pub mod agent;
pub(crate) mod approvals;
pub mod client;
pub mod protocol;
#[cfg(test)]
mod schema_tests;

pub use client::{CodexAppServer, ServerEvent, SpawnOptions};
