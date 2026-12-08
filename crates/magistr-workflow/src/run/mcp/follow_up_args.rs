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
    /// The follow-up items to act on, one path or a list. One call handles
    /// them together: a dismissal records one decision note for all of them.
    #[serde(default, deserialize_with = "crate::infra::coerce::string_or_seq")]
    #[schemars(required, !default)]
    pub(crate) paths: Vec<String>,
    #[serde(default)]
    pub(crate) step_id: Option<String>,
    #[serde(default)]
    pub(crate) reason: Option<String>,
    #[serde(default)]
    pub(crate) to_step_id: Option<String>,
}
