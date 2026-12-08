use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

// Structured result returned by `run_follow_up`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct FollowUpActionOutput {
    pub(crate) action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) to_step_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) decision_note: Option<u64>,
    /// Each item acted on, with the step that now holds it.
    pub(crate) follow_ups: Vec<FollowUpOnStepOutput>,
}

// One follow-up item in a `run_follow_up` result.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct FollowUpOnStepOutput {
    pub(crate) step_id: String,
    pub(crate) follow_up: Value,
}
