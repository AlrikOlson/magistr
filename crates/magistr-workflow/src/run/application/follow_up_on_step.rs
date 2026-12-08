use serde::{Deserialize, Serialize};

use crate::run::domain::follow_up::StepFollowUp;

/// A follow-up item and the step that holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FollowUpOnStep {
    pub step_id: String,
    pub follow_up: StepFollowUp,
}
