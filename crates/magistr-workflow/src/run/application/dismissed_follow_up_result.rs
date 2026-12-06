use serde::{Deserialize, Serialize};

use crate::run::domain::follow_up::StepFollowUp;

/// Result of dismissing a follow-up item after recording its reason in the decision log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DismissedFollowUpResult {
    pub step_id: String,
    pub decision_note: u64,
    pub follow_up: StepFollowUp,
}
