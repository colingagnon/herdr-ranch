//! herdr-ranch: declarative herdr workspaces.
//!
//! One TOML file declares workspaces, tabs, panes, the programs in them,
//! and coding agents with their own identity and memory. `ranch apply`
//! builds what is missing. herdr hooks start each program when its
//! workspace gets focus. See `docs/SPEC.md`.
//!
//! The crate is a library plus the `ranch` binary. The library is not a
//! stable API; it exists so that the binary stays thin and testable.

#![warn(missing_docs, clippy::missing_docs_in_private_items)]

pub mod agent;
pub mod agents_md;
pub mod apply;
pub mod config;
pub mod diff;
pub mod export;
pub mod herdr;
pub mod hooks;
pub mod paths;
pub mod plan;
pub mod ports;
pub mod preflight;
pub mod repo;
pub mod run;
pub mod shell;
pub mod state;
pub mod status;
pub mod tokens;
