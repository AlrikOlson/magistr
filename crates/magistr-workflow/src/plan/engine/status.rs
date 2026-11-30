//! Filter and page one observed plan before projecting the task rows.
use regex::{Regex, RegexBuilder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Plan, PlanEngine, Task, TaskStatus};

#[derive(Debug, Default, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StatusQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

pub(super) struct Page {
    pub rows: Vec<Value>,
    pub total: usize,
    pub active_shown: usize,
    pub next: Option<StatusQuery>,
}

impl StatusQuery {
    fn cursor_for(&self, plan: &Plan, offset: usize) -> String {
        // Bind to the complete observation and filters, including equal-priority
        // task order. No snapshot cache or persistent cursor state is needed.
        let bytes = serde_json::to_vec(&(plan, &self.query, &self.feature, &self.status, offset))
            .expect("plan records and query strings serialize");
        format!("{offset}.{}", hex::encode(Sha256::digest(bytes)))
    }

    fn offset(&self, plan: &Plan) -> Result<usize, String> {
        let Some(cursor) = &self.cursor else {
            return Ok(0);
        };
        let offset = cursor
            .split_once('.')
            .and_then(|(offset, _)| offset.parse().ok())
            .ok_or("Invalid cursor. Repeat the original plan_status call without cursor.")?;
        if self.cursor_for(plan, offset) != *cursor {
            return Err("The plan or filters changed, or the cursor is invalid. Repeat the original plan_status call without cursor.".into());
        }
        Ok(offset)
    }

    pub(super) fn page(&self, plan: &Plan) -> Result<Page, String> {
        let status = self
            .status
            .as_deref()
            .map(|s| {
                serde_json::from_value::<TaskStatus>(Value::String(s.into()))
                    .map_err(|e| e.to_string())
            })
            .transpose()?;
        let pattern = self
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(|q| {
                RegexBuilder::new(&regex::escape(q))
                    .case_insensitive(true)
                    .build()
            })
            .transpose()
            .map_err(|e| format!("Invalid search text: {e}"))?;
        let offset = self.offset(plan)?;
        let mut matches = Vec::new();
        for task in &plan.tasks {
            if !status.map_or_else(|| task.status.is_active(), |s| s == task.status)
                || self
                    .feature
                    .as_ref()
                    .is_some_and(|f| task.feature.as_ref() != Some(f))
            {
                continue;
            }
            let excerpt = match &pattern {
                Some(pattern) => match matching_excerpt(task, pattern) {
                    Some(text) => Some(text),
                    None => continue,
                },
                None => None,
            };
            matches.push((task, excerpt));
        }
        matches.sort_by_key(|(task, _)| task.priority);
        let total = matches.len();
        let end = total.min(offset.saturating_add(PlanEngine::STATUS_LIST_CAP));
        let slice = matches.get(offset..end).ok_or("Invalid cursor offset.")?;
        let rows = slice
            .iter()
            .map(|(task, excerpt)| {
                let mut row = PlanEngine::task_summary(task);
                if let Some(text) = excerpt {
                    row["excerpt"] = text.clone().into();
                }
                row
            })
            .collect();
        Ok(Page {
            rows,
            total,
            active_shown: slice
                .iter()
                .filter(|(task, _)| task.status.is_active())
                .count(),
            next: (end < total).then(|| Self {
                cursor: Some(self.cursor_for(plan, end)),
                ..self.clone()
            }),
        })
    }
}

fn matching_excerpt(task: &Task, pattern: &Regex) -> Option<String> {
    std::iter::once(&task.title)
        .chain(std::iter::once(&task.description))
        .chain(&task.acceptance)
        .find_map(|text| {
            let hit = pattern.find(text)?;
            let start = text[..hit.start()]
                .char_indices()
                .rev()
                .nth(31)
                .map_or(0, |(i, _)| i);
            Some(text[start..].chars().take(140).collect())
        })
}

impl PlanEngine {
    pub(super) fn task_summary(c: &Task) -> serde_json::Value {
        let mut row = serde_json::json!({
            "id": c.id,
            "title": Self::truncate_title(&c.title),
            "name": c.name,
            "status": c.status,
            "priority": c.priority,
            "band": crate::infra::coerce::priority_band(c.priority),
            "deps": c.deps,
            "has_reprioritize_proposal": c.reprioritize.is_some(),
            "has_status_proposal": c.status_proposal.is_some(),
            "has_title_proposal": c.title_proposal.is_some(),
        });
        if let Some(b) = &c.waiting_on {
            row["waiting_on"] = serde_json::json!(b.kind.as_wire());
        }
        if let Some(g) = &c.feature {
            row["feature"] = serde_json::json!(g);
        }
        row
    }
}

#[cfg(test)]
#[path = "status.tests.rs"]
mod tests;
