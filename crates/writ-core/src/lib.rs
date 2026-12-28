//! writ-core — Core library for the AI-native version control system.
//!
//! Writ is a VCS designed for LLMs and multi-agent development fleets.
//! Its core primitives are **specs** (not branches), **seals** (not commits),
//! and **convergence** (not merging).

#[macro_use]
pub mod template;

pub mod agent;
pub mod analytics;
pub mod auto_seal;
#[cfg(feature = "bridge")]
pub mod bridge;
pub mod config;
pub mod context;
pub mod convergence;
pub mod crypto;
pub mod diff;
pub mod doctor;
pub mod env_scan;
pub mod error;
pub mod format;
pub mod fsutil;
pub mod gc;
#[cfg(feature = "bridge")]
pub mod git_ops;
pub mod handoff;
pub mod hash;
pub mod hook_log;
pub mod hooks;
pub mod ignore;
pub mod index;
pub mod keystore;
pub mod locate;
pub mod lock;
pub mod migrate;
pub mod notes;
pub mod object;
pub mod own_writes;
pub mod platform;
pub mod proposal;
pub mod receipt;
pub mod remote;
pub mod repair;
pub mod repo;
pub mod seal;
pub mod seal_scope;
pub mod security;
pub mod settings;
pub mod skills;
pub mod slash_commands;
pub mod spec;
pub mod stat_cache;
pub mod state;
pub mod status;
pub mod watch;
pub mod why;
pub mod workspace;
pub mod worktree_status;

pub use error::{WritError, WritResult};
pub use repo::Repository;
