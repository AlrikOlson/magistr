use schemars::JsonSchema;
use serde::Deserialize;

// Requested follow-up action.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FollowUpAction {
    Dismiss,
    Handoff,
    Reopen,
    #[default]
    #[serde(other)]
    Unknown,
}

// Arguments for `run_follow_up`.
#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct FollowUpArgs {
    #[serde(default)]
    #[schemars(required, !default)]
    pub(crate) action: FollowUpAction,
    #[serde(default)]
    #[schemars(required, !default)]
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) step_id: Option<String>,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    #[serde(default)]
    pub(crate) to_step_id: Option<String>,
}
