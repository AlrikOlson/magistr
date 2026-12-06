use serde::{Deserialize, Serialize};

use crate::run::domain::{follow_up::StepFollowUp, step::StepStatus};

/// Follow-up items tracked on one step of the current run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StepFollowUpsView {
    pub step_id: String,
    pub step_title: String,
    pub step_status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_session_id: Option<String>,
    pub follow_ups: Vec<StepFollowUp>,
}
