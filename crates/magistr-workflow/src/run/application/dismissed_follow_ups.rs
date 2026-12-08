use serde::{Deserialize, Serialize};

use super::FollowUpOnStep;

/// Follow-up items dismissed together, after one decision note recorded the
/// reason that covers all of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DismissedFollowUps {
    pub decision_note: u64,
    pub follow_ups: Vec<FollowUpOnStep>,
}
