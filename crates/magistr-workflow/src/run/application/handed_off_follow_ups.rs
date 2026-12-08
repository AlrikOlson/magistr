use serde::{Deserialize, Serialize};

use crate::run::domain::follow_up::StepFollowUp;

/// Follow-up items handed off together from one step to a pending step, as
/// they now stand on the destination step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HandedOffFollowUps {
    pub from_step_id: String,
    pub to_step_id: String,
    pub follow_ups: Vec<StepFollowUp>,
}
