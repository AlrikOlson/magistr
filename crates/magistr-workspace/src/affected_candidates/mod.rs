//! Affected workspace candidates derived from symbol-level changes and live workspace files.
//!
//! Pairs changed source files with companion tests and searches across code,
//! tests, and documentation for identifier mentions of changed symbols,
//! splitting high-signal narrow matches that block review from broader or
//! ambiguous informational results.

mod affected_candidate;
mod affected_candidates_options;
mod affected_candidates_report;
mod bound_kind;
mod bound_reached;
mod candidate_cause;
mod candidate_confidence;
mod candidate_disposition;
mod candidate_kind;
mod candidate_location;
mod candidate_match;
mod classify;
mod compute;
mod live_corpus;

pub use affected_candidate::AffectedCandidate;
pub use affected_candidates_options::AffectedCandidatesOptions;
pub use affected_candidates_report::AffectedCandidatesReport;
pub use bound_kind::BoundKind;
pub use bound_reached::BoundReached;
pub use candidate_cause::CandidateCause;
pub use candidate_confidence::CandidateConfidence;
pub use candidate_disposition::CandidateDisposition;
pub use candidate_kind::CandidateKind;
pub use candidate_location::CandidateLocation;
pub use candidate_match::CandidateMatch;
pub(crate) use compute::compute_affected_candidates;
pub(crate) use live_corpus::LiveWorkspaceCorpus;
