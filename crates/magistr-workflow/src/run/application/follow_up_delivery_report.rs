use serde::{Deserialize, Serialize};

/// Session-scoped follow-up count change report for reply delivery.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FollowUpDeliveryReport {
    pub previous_open_count: usize,
    pub open_count: usize,
    pub open_blocking_count: usize,
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_line: Option<String>,
}
