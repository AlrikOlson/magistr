use serde::{Deserialize, Serialize};

use crate::run::domain::follow_up::StepFollowUp;

/// Result of handing off a follow-up item to a pending step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HandoffFollowUpResult {
    pub from_step_id: String,
    pub to_step_id: String,
    pub follow_up: StepFollowUp,
}
