//! Shared infrastructure used by both tool families: project identity,
//! sessions, persistence, broadcast, typed cross-references.

mod atomic_file;
pub mod broadcast;
pub mod checked_tool_result;
pub mod coerce;
pub mod cross_ref;
pub mod epoch_key;
mod mutation_error;
pub mod persistence;
pub mod project_id;
mod project_location;
pub use project_location::ProjectLocation;
pub mod repo_sync;
mod resolve_project_id_from;
pub mod seq_key;
pub mod session;
#[cfg(test)]
pub mod source_check;
mod store_read;
pub(crate) mod store_stamp;
mod stored_ref_words;
pub mod tool_failure;
pub mod tool_input;
pub mod tool_result;
pub mod transaction;
mod versioned_document;

pub use atomic_file::AtomicFile;
pub use broadcast::{Broadcaster, EmitError, Family};
pub use cross_ref::{
    CheckName, CrossRef, ExternalId, ParseError, ProgressId, ProviderId, StepId, StepNumber,
};
pub use epoch_key::EPOCH_KEY;
pub use magistr_workflow_contracts::StoreStamp;
pub use persistence::{Domain, Persistence, PersistenceConfig};
pub use project_id::{
    IdSource, PROJECT_DIR, PROJECT_FILE, PROJECT_SEP, ProjectIdentity, declared_identity_in,
    find_project_file, namespace_session_id, project_display_name, project_id_for_path,
    resolve_project_id, resolve_project_id_with,
};
pub use repo_sync::{
    MirrorJob, MirrorWorker, PromoteOutcome, RecordCtx, RepoSink, SyncTarget, discover_repo_root,
    file_attribution, shared_from_env,
};
pub use resolve_project_id_from::resolve_project_id_from;
pub use seq_key::SEQ_KEY;
pub use session::resolve_default_session_id;
pub(crate) use store_read::read_json;
pub use stored_ref_words::StoredRefWords;
pub use versioned_document::versioned_document;
