//! Hive Mind's engine, shared by the desktop app, the server and the commands.
//! `docs/code-layout.md` says what lives where.

pub mod ai;
pub mod common;
pub mod project;
pub mod team;

// Every module is also reachable from the top, as `hive_mind::cli` or `crate::cli`.
pub use ai::{activity, cli, discovery, mcp, mcp_catalog, provider, usage};
pub use common::{api, errors, model};
pub use project::{attachments, checks, folder, git, github, instructions, lessons, memory, vault_import, workspace};
pub use team::{flow, library, policy, scheduler, template};
