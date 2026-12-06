//! Build unified record envelopes from local domain records.
//! Each builder maps a family's domain object to the envelope: the object
//! itself becomes `record`, and its links become graph `edges`.

use crate::cloud::envelope::{Edge, Family, Kind, UnifiedRecordEnvelope, edges_from_refs};
use crate::decision::domain::note::Note;
use crate::plan::domain::{Task, TrackerLink, TrackerOptIn};
use crate::request::domain::Request;
use crate::run::domain::check::Check;
use crate::run::domain::goal::Goal;
use crate::run::domain::progress::Progress;
use crate::run::domain::step::Step;

/// The cycle key — the stable wire identity of one run cycle, derived from
/// the goal's `created_at` (the same identity the disk merge uses). All
/// four run kinds prefix their wire ids with it, so ids never collide across
/// cycles (sync-run-full — the bare numeric progress ids collided LIVE: every
/// cycle's `progress 1` overwrote the previous one's). Characters outside the
/// contract id alphabet (`[A-Za-z0-9:._-]`) are mapped to `-`.
#[must_use]
pub fn cycle_key(goal_created_at: &str) -> String {
    let sanitized: String = goal_created_at
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("obj-{sanitized}")
}

/// Extract the `task:<slug>` reference the /plan loop embeds in goal
/// text, so the goal record carries a graph edge to its plan task.
fn task_reference(text: &str) -> Option<String> {
    let start = text.find("task:")?;
    let slug: String = text[start + "task:".len()..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    (!slug.is_empty()).then(|| format!("task:{slug}"))
}

/// Build the cloud envelope for a run goal. Wire id = the cycle key;
/// re-push after status changes (defined → shipped) updates in place.
#[must_use]
pub fn from_goal(tenant: &str, cycle: &str, goal: &Goal) -> UnifiedRecordEnvelope {
    let record = serde_json::to_value(goal).unwrap_or(serde_json::Value::Null);
    let mut edges = Vec::new();
    if let Some(reference) =
        task_reference(&goal.description).or_else(|| task_reference(&goal.scope))
    {
        edges.push(Edge {
            target: reference,
            relation: Some("realizes".into()),
        });
    }
    let created = goal.created_at.clone().unwrap_or_default();
    UnifiedRecordEnvelope::owner(
        tenant,
        Family::Run,
        Kind::Goal,
        cycle.to_string(),
        created,
        record,
        edges,
    )
}

/// Build the cloud envelope for a run step. Wire id = `<cycle>.<step_id>`;
/// every lifecycle transition re-pushes the full step state in place. The
/// store requires `record.id == envelope.id`, so the payload carries the wire
/// id and keeps the per-cycle step id as `local_id`. `created` falls back to
/// the goal's clock for steps that haven't started yet.
#[must_use]
pub fn from_run_step(
    tenant: &str,
    cycle: &str,
    goal_created_at: &str,
    step: &Step,
) -> UnifiedRecordEnvelope {
    let wire_id = format!("{cycle}.{}", step.id);
    let mut record = serde_json::to_value(step).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = record.as_object_mut() {
        obj.insert(
            "local_id".into(),
            serde_json::Value::String(step.id.clone()),
        );
        obj.insert("id".into(), serde_json::Value::String(wire_id.clone()));
    }
    let edges = vec![Edge {
        target: format!("goal:{cycle}"),
        relation: Some("part_of".into()),
    }];
    let created = step
        .started_at
        .clone()
        .unwrap_or_else(|| goal_created_at.to_string());
    UnifiedRecordEnvelope::owner(
        tenant,
        Family::Run,
        Kind::RunStep,
        wire_id,
        created,
        record,
        edges,
    )
}

/// Build the cloud envelope for a check result. Checks have no id of
/// their own — identity is the append-only index within the owning step
/// (`<cycle>.<step_id>.check-<seq>`), stable across re-pushes; `created` is
/// the check's own timestamp.
#[must_use]
pub fn from_check(
    tenant: &str,
    cycle: &str,
    step_id: &str,
    seq: usize,
    check: &Check,
) -> UnifiedRecordEnvelope {
    let record = serde_json::to_value(check).unwrap_or(serde_json::Value::Null);
    let edges = vec![Edge {
        target: format!("step:{cycle}.{step_id}"),
        relation: Some("verifies".into()),
    }];
    UnifiedRecordEnvelope::owner(
        tenant,
        Family::Run,
        Kind::Check,
        format!("{cycle}.{step_id}.check-{seq}"),
        check.timestamp.clone(),
        record,
        edges,
    )
}

/// Build the cloud envelope for an approval (webapp-approval-gates).
/// Unlike the other run kinds, a check's id is its own UUID rather than a
/// cycle-scoped key: the check is born ON the cloud (it exists to be answered
/// from a browser) and its id must survive `run_reset` and cycle turnover
/// while an agent is still waiting on it.
#[must_use]
pub fn from_approval(
    tenant: &str,
    check: &crate::run::approval::Approval,
    step_id: Option<&str>,
) -> UnifiedRecordEnvelope {
    let record = serde_json::to_value(check).unwrap_or(serde_json::Value::Null);
    let edges = step_id
        .map(|tid| {
            vec![Edge {
                target: format!("step:{tid}"),
                relation: Some("part_of".into()),
            }]
        })
        .unwrap_or_default();
    UnifiedRecordEnvelope::owner(
        tenant,
        Family::Run,
        Kind::Approval,
        check.id.clone(),
        check.opened_at.clone(),
        record,
        edges,
    )
}

/// The key the task's tracker state travels under inside `record`.
pub const TRACKER_SIDECAR: &str = "tracker";

/// Build the cloud envelope for a plan task — the task as `record`, its
/// `refs[]` as graph edges, and its tracker state as a sidecar.
///
/// # Why the tracker state is a sidecar and not a `Task` field
///
/// [`TrackerLink`] and [`TrackerOptIn`] are keyed by `(task_id, provider)` and
/// live on [`Plan`], not on [`Task`] — deliberately, so `tracker` never
/// learns that plans exist. But they still have to reach the other machine:
/// without the link, a second machine has no binding, mints its own twin, and
/// the task ends up with two tickets; without the opt-in, it does not know the
/// task is in scope at all.
///
/// A new cloud record kind would be the tidy answer and is the wrong one: the
/// reconcile path silently SKIPS records whose kind it does not recognize, so
/// any client older than the change would drop tracker state without saying so.
/// Riding the task envelope is additive instead — `record` is
/// `additionalProperties`-open in the contract, and the read side deserializes
/// `record` into [`Task`], where serde ignores unknown fields. So an old client
/// reading a new envelope simply does not see the sidecar, which is the correct
/// degradation.
///
/// The cost, paid in [`PlanEngine::touch_task_for_link`]: both sides resolve
/// tasks by strict `updated_at` recency, so a tracker write must bump the
/// task's stamp or the peer declines the envelope as not-newer.
///
/// [`TrackerLink`]: crate::plan::domain::TrackerLink
/// [`TrackerOptIn`]: crate::plan::domain::TrackerOptIn
/// [`Plan`]: crate::plan::domain::Plan
/// [`PlanEngine::touch_task_for_link`]: crate::plan::engine::PlanEngine
#[must_use]
pub fn from_task(
    tenant: &str,
    task: &Task,
    links: &[TrackerLink],
    opt_ins: &[TrackerOptIn],
) -> UnifiedRecordEnvelope {
    let mut record = serde_json::to_value(task).unwrap_or(serde_json::Value::Null);
    mark_unprovable_origin(&mut record, task.project_id.as_ref());
    if (!links.is_empty() || !opt_ins.is_empty())
        && let Some(obj) = record.as_object_mut()
    {
        obj.insert(
            TRACKER_SIDECAR.to_string(),
            serde_json::json!({ "links": links, "opt_ins": opt_ins }),
        );
    }
    UnifiedRecordEnvelope::owner(
        tenant,
        Family::Plan,
        Kind::Task,
        task.id.clone(),
        task.created_at.clone(),
        record,
        edges_from_refs(&task.refs),
    )
}

/// Send an UNPROVABLE origin across the wire as unprovable, instead of letting
/// the pusher's identity fill the gap.
///
/// `Task::project_id` and `Request::project_id` are `Option`, and both carry
/// `skip_serializing_if = "Option::is_none"`, so a record with no origin reaches
/// [`UnifiedRecordEnvelope::owner`] with the key ABSENT — where
/// `.entry().or_insert_with(tenant)` helpfully supplies the pushing project.
/// That is how a record of unknown origin becomes provably ours.
///
/// It is not hypothetical. On 2026-06-15 a cleanup in another project retired
/// 22 tasks that had bled in from this one. Obsoleting is a mutation, sync is
/// write-through on mutation, and the push stamped every one of them with the
/// cleaning project's id — so the act of retiring the intruders is what made
/// them permanently the cleaner's own, self-consistent and invisible to `prune`,
/// which by design only removes what provably belongs to someone else.
///
/// `or_insert_with` cannot tell "unstamped because it predates the stamp and is
/// genuinely mine" from "unstamped because it bled in from elsewhere" — both are
/// `None`. So neither may be claimed here. Writing an explicit null keeps the
/// key present (so the stamp does not fire) and keeps it non-matching for
/// [`crate::cloud::pull`]'s `record_is_local`, which compares `as_str()`.
///
/// The store already refuses to DELETE on the strength of a `None`
/// (the standalone binary's retired `store_health` command); this is the same refusal in the other
/// direction, and `adopt` remains the one deliberate path from `None` to ours.
fn mark_unprovable_origin(record: &mut serde_json::Value, origin: Option<&String>) {
    if origin.is_none()
        && let Some(obj) = record.as_object_mut()
    {
        obj.insert("project_id".to_string(), serde_json::Value::Null);
    }
}

/// Build the cloud envelope for a request — the request as `record`, its
/// `refs[]` as graph edges. (The local-only `raised_at`/`snooze_until`
/// fields are omitted when unset and ignored by the backend.)
#[must_use]
pub fn from_request(tenant: &str, request: &Request) -> UnifiedRecordEnvelope {
    let mut record = serde_json::to_value(request).unwrap_or(serde_json::Value::Null);
    mark_unprovable_origin(&mut record, request.project_id.as_ref());
    UnifiedRecordEnvelope::owner(
        tenant,
        Family::Request,
        Kind::Request,
        request.id.clone(),
        request.created.clone(),
        record,
        edges_from_refs(&request.refs),
    )
}

/// Build the cloud envelope for a run progress — the progress as `record`, with a
/// `step:<id>` edge to its step and a labeled `decision:<n>` edge to the reasoning
/// step it derives from (when set). The richest edge case in the graph.
#[must_use]
pub fn from_progress(tenant: &str, cycle: &str, progress: &Progress) -> UnifiedRecordEnvelope {
    let wire_id = format!("{cycle}.progress-{}", progress.id);
    let mut record = serde_json::to_value(progress).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = record.as_object_mut() {
        obj.insert("local_id".into(), serde_json::Value::from(progress.id));
        obj.insert("id".into(), serde_json::Value::String(wire_id.clone()));
    }
    let mut edges = vec![Edge::to(format!("step:{cycle}.{}", progress.step_id))];
    if let Some(step) = progress.note {
        edges.push(Edge {
            target: format!("decision:{step}"),
            relation: Some("realizes".into()),
        });
    }
    UnifiedRecordEnvelope::owner(
        tenant,
        Family::Run,
        Kind::Progress,
        wire_id,
        progress.timestamp.clone(),
        record,
        edges,
    )
}

/// Build the cloud envelope for a decision note — the note as `record`, with a
/// labeled `decision:<n>` edge per dependency (the decision log's dependency
/// graph). A dependency's relation is kept only if it's one of the schema's
/// decision relations (`supports`/`refutes`/`depends_on`); any other value is
/// dropped to unlabeled, mirroring the engine's allowlist.
pub fn from_note(
    tenant: &str,
    note: &Note,
) -> Result<UnifiedRecordEnvelope, magistr_workflow_contracts::ReadError> {
    use magistr_workflow_contracts::{ReadError, ReadErrorKind};
    let id = note
        .record_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| {
            ReadError::new(
                ReadErrorKind::Identity,
                "This reasoning record has no identity.",
            )
        })?;
    let record = serde_json::to_value(note)
        .map_err(|error| ReadError::new(ReadErrorKind::Decode, error.to_string()))?;
    let edges = note
        .dependencies
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|d| Edge {
            target: format!("decision:{}", d.note()),
            relation: d
                .relation()
                .filter(|r| matches!(*r, "supports" | "refutes" | "depends_on"))
                .map(str::to_string),
        })
        .collect();
    Ok(UnifiedRecordEnvelope::owner(
        tenant,
        Family::Decision,
        Kind::Note,
        id.to_owned(),
        note.timestamp.clone().unwrap_or_default(),
        record,
        edges,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::domain::{Task, TaskStatus};

    fn task() -> Task {
        Task {
            tier: None,
            id: "saas-cloud-sync-roadmap".into(),
            title: "t".into(),
            name: crate::plan::name::derive("saas-cloud-sync-roadmap"),
            status: TaskStatus::InProgress,
            priority: 428,
            description: String::new(),
            content: None,
            feature: None,
            notes: String::new(),
            acceptance: vec![],
            deps: vec!["saas-cloud-client".into()],
            refs: vec!["decision:3".into(), "request:abc".into()],
            shared: false,
            reprioritize: None,
            status_proposal: None,
            title_proposal: None,
            retired_reason: None,
            waiting_on: None,
            project_id: None,
            created_at: "2026-06-08T00:00:00Z".into(),
            updated_at: "2026-06-08T00:00:00Z".into(),
        }
    }

    fn run_step(id: &str, started_at: &str) -> crate::run::domain::step::Step {
        use crate::run::domain::step::{Step, StepStatus, StepType};
        Step {
            id: id.into(),
            title: "Implement the thing".into(),
            step_type: StepType::Implement,
            status: StepStatus::Active,
            estimate: None,
            started_at: Some(started_at.into()),
            completed_at: None,
            artifacts: vec![],
            checks: vec![],
            progress: vec![],
            waiting_reason: None,
            decision_thread: None,
            owner_session_id: None,
            follow_ups: vec![],
        }
    }

    fn validator() -> jsonschema::Validator {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../subsystems/workflow/contract/unified-record-envelope.schema.json"
        );
        let schema: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        jsonschema::validator_for(&schema).unwrap()
    }

    fn assert_schema_valid(envelope: &UnifiedRecordEnvelope) {
        let value = serde_json::to_value(envelope).unwrap();
        let errors: Vec<String> = validator()
            .iter_errors(&value)
            .map(|e| e.to_string())
            .collect();
        assert!(errors.is_empty(), "schema errors: {errors:?}");
    }

    #[test]
    fn from_task_builds_a_schema_valid_envelope_with_edges() {
        let envelope = from_task("magistr-676f38", &task(), &[], &[]);
        assert_eq!(envelope.edges.len(), 2);
        assert_eq!(envelope.edges[0].target, "decision:3");
        assert_eq!(envelope.id, "saas-cloud-sync-roadmap");
        assert_schema_valid(&envelope);
    }

    /// A task with no tracker state must serialize to the EXACT bytes it did
    /// before the sidecar existed. If an empty `tracker: {}` key appeared, every
    /// unprojected task in every store would look changed.
    #[test]
    fn a_task_with_no_tracker_state_carries_no_sidecar() {
        let envelope = from_task("t", &task(), &[], &[]);
        assert!(
            envelope.record.get(TRACKER_SIDECAR).is_none(),
            "silence must be byte-identical to the pre-sidecar wire form"
        );
        assert_schema_valid(&envelope);
    }

    /// The link is what stops a second machine minting a twin, so it has to
    /// reach the wire — and the envelope has to stay contract-valid carrying it,
    /// since `record` is the one open part of the schema.
    #[test]
    fn tracker_state_rides_the_task_envelope() {
        let link = TrackerLink {
            task_id: "saas-cloud-sync-roadmap".into(),
            provider: "github".into(),
            external_id: "owner/repo#12".into(),
            our_last_write_hash: "abc".into(),
            last_seen_version: Some("3".into()),
            our_last_relations_hash: None,
            our_last_authored_hash: None,
            created_at: "2026-07-25T09:00:00Z".into(),
            updated_at: "2026-07-25T09:00:00Z".into(),
        };
        let opt_in = TrackerOptIn {
            task_id: "saas-cloud-sync-roadmap".into(),
            provider: "github".into(),
            enabled: true,
            updated_at: "2026-07-25T09:00:00Z".into(),
        };
        let envelope = from_task(
            "t",
            &task(),
            std::slice::from_ref(&link),
            std::slice::from_ref(&opt_in),
        );

        let sidecar = envelope
            .record
            .get(TRACKER_SIDECAR)
            .expect("tracker state must travel");
        let links: Vec<TrackerLink> =
            serde_json::from_value(sidecar["links"].clone()).expect("links round-trip");
        let opt_ins: Vec<TrackerOptIn> =
            serde_json::from_value(sidecar["opt_ins"].clone()).expect("opt-ins round-trip");
        assert_eq!(links, vec![link]);
        assert_eq!(opt_ins, vec![opt_in]);

        // The sidecar must not disturb the parts the contract DOES police.
        assert_eq!(envelope.id, "saas-cloud-sync-roadmap");
        assert_schema_valid(&envelope);
    }

    /// An old client reading a new envelope must still get its task: `record`
    /// deserializes into `Task`, and serde ignores the unknown sidecar key.
    /// That degradation is the whole reason this is not a new record kind.
    #[test]
    fn an_older_client_still_reads_the_task_through_the_sidecar() {
        let link = TrackerLink {
            task_id: "saas-cloud-sync-roadmap".into(),
            provider: "github".into(),
            external_id: "owner/repo#12".into(),
            our_last_write_hash: "abc".into(),
            last_seen_version: None,
            our_last_relations_hash: None,
            our_last_authored_hash: None,
            created_at: "2026-07-25T09:00:00Z".into(),
            updated_at: "2026-07-25T09:00:00Z".into(),
        };
        let envelope = from_task("t", &task(), &[link], &[]);
        let decoded: Task =
            serde_json::from_value(envelope.record.clone()).expect("task still decodes");
        assert_eq!(decoded.id, "saas-cloud-sync-roadmap");
    }

    #[test]
    fn from_request_builds_a_schema_valid_envelope_with_edges() {
        use crate::request::domain::{RequestKind, RequestStatus};
        let request = Request {
            id: "b3e1c0de-0000-4000-8000-000000000000".into(),
            kind: RequestKind::Bug,
            from: "dana".into(),
            body: "it crashes on save".into(),
            content: None,
            created: "2026-06-08T00:00:00Z".into(),
            status: RequestStatus::New,
            enrichment: vec![],
            refs: vec!["task:saas-cloud-sync-request".into(), "decision:5".into()],
            raised_at: None,
            snooze_until: None,
            project_id: None,
        };
        let envelope = from_request("magistr-676f38", &request);
        assert_eq!(envelope.edges.len(), 2);
        assert_eq!(envelope.edges[0].target, "task:saas-cloud-sync-request");
        assert_eq!(envelope.id, request.id);
        assert_schema_valid(&envelope);
    }

    #[test]
    fn from_progress_builds_a_schema_valid_envelope_with_step_and_decision_edges() {
        use crate::run::domain::progress::{Progress, ProgressType};
        let progress = Progress {
            id: 42,
            step_id: "impl-shipcloud".into(),
            timestamp: "2026-06-08T00:00:00Z".into(),
            progress_type: ProgressType::Code,
            description: "wired the hook".into(),
            files_touched: vec!["src/run/engine/mod.rs".into()],
            tools_used: vec!["Edit".into()],
            result: String::new(),
            note: Some(7),
        };
        let envelope = from_progress("magistr-676f38", "obj-2026-06-08T00:00:00Z", &progress);
        assert_eq!(envelope.id, "obj-2026-06-08T00:00:00Z.progress-42");
        assert_eq!(envelope.record["id"], envelope.id);
        assert_eq!(envelope.record["local_id"], 42);
        assert_eq!(envelope.edges.len(), 2);
        assert_eq!(
            envelope.edges[0].target,
            "step:obj-2026-06-08T00:00:00Z.impl-shipcloud"
        );
        assert_eq!(envelope.edges[1].target, "decision:7");
        assert_eq!(envelope.edges[1].relation.as_deref(), Some("realizes"));
        assert_schema_valid(&envelope);
    }

    /// EVERY synced family stamps `record.project_id` on push, and a family
    /// that already carries its own keeps it (sync-project-scope).
    ///
    /// This is the push half of the org-tenant bleed, and it had no test at
    /// all: deleting the stamp from `Envelope::new` left all 76 cloud tests
    /// green, because schema validity does not require the field and every
    /// other assertion is about ids and edges. The read-side filter is well
    /// gated and is the half that LOOKS load-bearing, but the two are one
    /// mechanism — with the stamp gone the filter rejects every record as
    /// unstamped and cloud sync degrades to a silent no-op in both directions.
    ///
    /// It walks the builders rather than picking one, so a family added later
    /// that routes around `Envelope::new` fails here instead of bleeding.
    #[test]
    fn every_family_stamps_the_source_project_on_the_record() {
        use crate::decision::domain::note::Note;
        use crate::request::domain::{RequestKind, RequestStatus};
        use crate::run::domain::check::{Check, CheckType};
        use crate::run::domain::goal::{Goal, GoalStatus, VerificationMode};
        use crate::run::domain::progress::{Progress, ProgressType};
        use serde_json::json;

        const US: &str = "magistr-676f38";
        let cycle = "obj-2026-06-08T00:00:00Z";

        let request = Request {
            id: "b3e1c0de-0000-4000-8000-000000000000".into(),
            kind: RequestKind::Bug,
            from: "dana".into(),
            body: "it crashes on save".into(),
            content: None,
            created: "2026-06-08T00:00:00Z".into(),
            status: RequestStatus::New,
            enrichment: vec![],
            refs: vec![],
            raised_at: None,
            snooze_until: None,
            project_id: None,
        };
        let step: Note = serde_json::from_value(json!({
            "note": 909,
            "record_id": "step-909",
            "estimated_total": 910,
            "purpose": "x",
            "thought": "y",
            "outcome": "z",
            "timestamp": "2026-06-08T00:00:00Z"
        }))
        .expect("step fixture");
        let progress = Progress {
            id: 42,
            step_id: "impl-x".into(),
            timestamp: "2026-06-08T00:00:00Z".into(),
            progress_type: ProgressType::Code,
            description: "wired the hook".into(),
            files_touched: vec![],
            tools_used: vec![],
            result: String::new(),
            note: None,
        };
        let run_step = run_step("impl-x", "2026-06-08T00:00:00Z");
        let check = Check {
            check_result_id: None,
            check_type: CheckType::Test,
            name: "cargo test".into(),
            passed: true,
            details: String::new(),
            required: true,
            timestamp: "2026-06-08T00:00:00Z".into(),
            command: None,
            exit_code: None,
            verified: true,
            report: None,
            results: None,
        };

        // The two families whose origin is an `Option` must SAY they are ours;
        // the push no longer supplies it for them (see `mark_unprovable_origin`),
        // so a fixture that stayed `None` would now be asserting the laundering.
        let owned_task = Task {
            project_id: Some(US.into()),
            ..task()
        };
        let owned_request = Request {
            project_id: Some(US.into()),
            ..request.clone()
        };

        let built: Vec<(&str, UnifiedRecordEnvelope)> = vec![
            ("plan task", from_task(US, &owned_task, &[], &[])),
            ("request", from_request(US, &owned_request)),
            ("decision note", from_note(US, &step).unwrap()),
            ("run progress", from_progress(US, cycle, &progress)),
            (
                "run step",
                from_run_step(US, cycle, "2026-06-08T00:00:00Z", &run_step),
            ),
            (
                "run check",
                from_check(US, cycle, "2026-06-08T00:00:00Z", 0, &check),
            ),
        ];
        for (family, envelope) in &built {
            assert_eq!(
                envelope.record.get("project_id").and_then(|v| v.as_str()),
                Some(US),
                "{family} pushed a record with no source project: with tenant_id adopted by the \
                 backend, nothing downstream can tell it from another project's"
            );
        }

        // The other half: a family whose domain object already answers "which
        // project" keeps its OWN answer. Run goals carry project_id, and
        // overwriting it with the pushing tenant would relabel a record that
        // already knew better.
        let goal = Goal {
            description: "do the thing".into(),
            acceptance_criteria: vec![],
            constraints: vec![],
            scope: String::new(),
            verification: VerificationMode::Full,
            status: GoalStatus::Open,
            project_id: "some-other-project".into(),
            created_at: Some("2026-06-08T00:00:00Z".into()),
            completed_at: None,
        };
        let obj_env = from_goal(US, cycle, &goal);
        assert_eq!(
            obj_env.record.get("project_id").and_then(|v| v.as_str()),
            Some("some-other-project"),
            "the stamp overwrote a project identity the record already carried"
        );

        // THE THIRD CASE, and the one that actually bled: a record whose origin
        // is UNPROVABLE must cross the wire as explicitly unprovable. Filling it
        // in with the pusher is how 22 tasks became permanently another
        // project's — see `mark_unprovable_origin`. `None` is not evidence of
        // ownership in either direction: the store refuses to delete on it, so
        // it must refuse to claim on it too.
        for (family, envelope) in [
            ("plan task", from_task(US, &task(), &[], &[])),
            ("request", from_request(US, &request)),
        ] {
            assert_eq!(
                envelope.record.get("project_id"),
                Some(&serde_json::Value::Null),
                "{family}: an unprovable origin was laundered into the pusher's own"
            );
        }
    }

    #[test]
    fn cycle_key_is_contract_safe_and_deterministic() {
        // '+' is outside the id alphabet and must map to '-'.
        assert_eq!(
            cycle_key("2026-06-10T02:51:47.620058+00:00"),
            "obj-2026-06-10T02:51:47.620058-00:00"
        );
        assert_eq!(
            cycle_key("2026-06-10T02:51:47Z"),
            "obj-2026-06-10T02:51:47Z"
        );
    }

    #[test]
    fn run_cycle_builders_emit_schema_valid_cycle_scoped_envelopes() {
        use crate::run::domain::check::{Check, CheckType};
        use crate::run::domain::goal::{Goal, GoalStatus, VerificationMode};
        use crate::run::domain::step::{Step, StepStatus, StepType};

        let goal = Goal {
            description: "do the thing. task:sync-run-full".into(),
            acceptance_criteria: vec!["it works".into()],
            constraints: vec![],
            scope: String::new(),
            verification: VerificationMode::Full,
            status: GoalStatus::Open,
            project_id: "magistr-676f38".into(),
            created_at: Some("2026-06-10T02:51:47.620058+00:00".into()),
            completed_at: None,
        };
        let cycle = cycle_key(goal.created_at.as_deref().unwrap());

        let obj_env = from_goal("magistr-676f38", &cycle, &goal);
        assert_eq!(obj_env.id, cycle);
        // The task: reference embedded in the description becomes a graph edge.
        assert_eq!(obj_env.edges.len(), 1);
        assert_eq!(obj_env.edges[0].target, "task:sync-run-full");
        assert_eq!(obj_env.edges[0].relation.as_deref(), Some("realizes"));
        assert_schema_valid(&obj_env);

        let step = Step {
            id: "implement-x".into(),
            title: "Implement the thing".into(),
            step_type: StepType::Implement,
            status: StepStatus::Active,
            estimate: None,
            started_at: Some("2026-06-10T02:55:00Z".into()),
            completed_at: None,
            artifacts: vec![],
            checks: vec![],
            progress: vec![],
            waiting_reason: None,
            decision_thread: None,
            owner_session_id: None,
            follow_ups: vec![],
        };
        let step_env = from_run_step(
            "magistr-676f38",
            &cycle,
            goal.created_at.as_deref().unwrap(),
            &step,
        );
        assert_eq!(step_env.id, format!("{cycle}.implement-x"));
        // The store enforces record.id == envelope.id; the local id survives.
        assert_eq!(step_env.record["id"], step_env.id);
        assert_eq!(step_env.record["local_id"], "implement-x");
        assert_eq!(step_env.edges[0].target, format!("goal:{cycle}"));
        assert_schema_valid(&step_env);

        // A not-yet-started step still gets a valid `created` (the goal's clock).
        let unstarted = Step {
            started_at: None,
            ..step.clone()
        };
        let unstarted_env = from_run_step(
            "magistr-676f38",
            &cycle,
            goal.created_at.as_deref().unwrap(),
            &unstarted,
        );
        assert_eq!(unstarted_env.created, "2026-06-10T02:51:47.620058+00:00");
        assert_schema_valid(&unstarted_env);

        // Check names contain spaces — the id never embeds the name.
        let check = Check {
            check_result_id: None,
            check_type: CheckType::Test,
            name: "cargo test + clippy".into(),
            passed: true,
            details: "791 pass".into(),
            required: true,
            verified: true,
            command: Some("cargo test".into()),
            exit_code: Some(0),
            report: None,
            results: None,
            timestamp: "2026-06-10T02:56:00Z".into(),
        };
        let check_env = from_check("magistr-676f38", &cycle, "implement-x", 0, &check);
        assert_eq!(check_env.id, format!("{cycle}.implement-x.check-0"));
        assert_eq!(
            check_env.edges[0].target,
            format!("step:{cycle}.implement-x")
        );
        assert_schema_valid(&check_env);

        // Re-building the same logical entity yields the same identity (the
        // idempotent-upsert property the collision bug lacked).
        assert_eq!(
            from_run_step(
                "magistr-676f38",
                &cycle,
                goal.created_at.as_deref().unwrap(),
                &step
            )
            .idempotency_key,
            step_env.idempotency_key
        );
    }

    #[test]
    fn from_note_builds_a_schema_valid_envelope_with_normalized_dep_edges() {
        use crate::decision::domain::note::Note;
        use serde_json::json;
        let step: Note = serde_json::from_value(json!({
            "note": 909,
            "record_id": "step-909",
            "estimated_total": 910,
            "purpose": "x",
            "thought": "y",
            "outcome": "z",
            "dependencies": [8, {"note": 1, "relation": "supports"}, {"note": 2, "relation": "weird"}],
            "timestamp": "2026-06-08T00:00:00Z"
        }))
        .unwrap();
        let envelope = from_note("magistr-676f38", &step).unwrap();
        assert_eq!(envelope.id, "step-909");
        assert_eq!(envelope.edges.len(), 3);
        // bare dep → unlabeled
        assert_eq!(envelope.edges[0].target, "decision:8");
        assert_eq!(envelope.edges[0].relation, None);
        // tagged, schema-valid relation → kept
        assert_eq!(envelope.edges[1].target, "decision:1");
        assert_eq!(envelope.edges[1].relation.as_deref(), Some("supports"));
        // tagged, out-of-enum relation → dropped to unlabeled
        assert_eq!(envelope.edges[2].target, "decision:2");
        assert_eq!(envelope.edges[2].relation, None);
        assert_schema_valid(&envelope);
    }
}
