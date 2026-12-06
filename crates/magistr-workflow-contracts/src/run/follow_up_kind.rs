//! Target artifact kind for a step follow-up.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Category of the file referenced by a follow-up.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpKind {
    Source,
    Test,
    Doc,
}
