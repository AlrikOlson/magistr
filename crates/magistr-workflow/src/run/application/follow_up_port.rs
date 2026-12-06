use super::{ApplyFollowUpSync, FollowUpProbeSnapshot};

/// Host capability that observes source edits and read watermarks outside the
/// workflow engine lock so completion gates stay synchronized with live edits and reads.
pub trait FollowUpPort: Send + Sync {
    fn sync_for_session(
        &self,
        session_id: Option<&str>,
        probe: &FollowUpProbeSnapshot,
    ) -> Result<ApplyFollowUpSync, String>;
}
