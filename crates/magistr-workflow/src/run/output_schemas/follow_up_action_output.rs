use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

// Structured result returned by `run_follow_up`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct FollowUpActionOutput {
    pub(crate) action: String,
    pub(crate) step_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) to_step_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) decision_note: Option<u64>,
    pub(crate) follow_up: Value,
}
