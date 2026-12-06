use serde::{Deserialize, Serialize};

/// Input to observe workspace changes made outside Magistr tools since the persisted cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideChangesInput {
    #[serde(default)]
    pub session_id: String,
}
