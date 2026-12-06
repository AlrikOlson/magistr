//! One public MCP connection over the admitted workflow and working-copy owners.
mod access;
pub use access::Access;
mod catalog;
mod check;
mod client;
mod composition;
mod follow_ups;
mod service;

pub use check::check_connection;
pub use service::run_stdio_server;

pub(crate) use catalog::{DIRECT, Owner};
pub(crate) use client::custom_request;
pub(crate) use follow_ups::{
    WorkflowFollowUpProbe, candidates_to_step_follow_ups, probe_workflow_peer,
    report_session_follow_ups_peer, sync_once_peers,
};
pub(crate) use service::NativeConnection;

/// Whether the operation is exposed by the unified connection to MCP clients.
pub(crate) fn is_public_tool(name: &str) -> bool {
    DIRECT.iter().any(|(_, public, _)| *public == name) || matches!(name, "discover" | "execute")
}
