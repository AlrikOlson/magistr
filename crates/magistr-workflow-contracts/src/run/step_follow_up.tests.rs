use super::super::step::{Step, StepStatus, StepType};
use super::*;

#[test]
fn follow_up_statuses_and_vocabularies_round_trip_in_snake_case() {
    let statuses = [
        (FollowUpStatus::Open, "open"),
        (FollowUpStatus::LookedAt, "looked_at"),
        (FollowUpStatus::Changed, "changed"),
        (FollowUpStatus::Dismissed, "dismissed"),
        (FollowUpStatus::HandedOff, "handed_off"),
    ];
    for (status, expected) in statuses {
        let wire = serde_json::to_value(status).unwrap();
        assert_eq!(wire, serde_json::json!(expected));
        assert_eq!(
            serde_json::from_value::<FollowUpStatus>(wire).unwrap(),
            status
        );
    }

    for (disposition, expected) in [
        (FollowUpDisposition::Blocking, "blocking"),
        (FollowUpDisposition::Shown, "shown"),
    ] {
        let wire = serde_json::to_value(disposition).unwrap();
        assert_eq!(wire, serde_json::json!(expected));
        assert_eq!(
            serde_json::from_value::<FollowUpDisposition>(wire).unwrap(),
            disposition
        );
    }

    for (kind, expected) in [
        (FollowUpKind::Source, "source"),
        (FollowUpKind::Test, "test"),
        (FollowUpKind::Doc, "doc"),
    ] {
        let wire = serde_json::to_value(kind).unwrap();
        assert_eq!(wire, serde_json::json!(expected));
        assert_eq!(serde_json::from_value::<FollowUpKind>(wire).unwrap(), kind);
    }

    for (confidence, expected) in [
        (FollowUpConfidence::High, "high"),
        (FollowUpConfidence::Medium, "medium"),
        (FollowUpConfidence::Low, "low"),
    ] {
        let wire = serde_json::to_value(confidence).unwrap();
        assert_eq!(wire, serde_json::json!(expected));
        assert_eq!(
            serde_json::from_value::<FollowUpConfidence>(wire).unwrap(),
            confidence
        );
    }
}

#[test]
fn step_follow_up_round_trips_with_all_fields_populated() {
    for status in [
        FollowUpStatus::Open,
        FollowUpStatus::LookedAt,
        FollowUpStatus::Changed,
        FollowUpStatus::Dismissed,
        FollowUpStatus::HandedOff,
    ] {
        let follow_up = StepFollowUp {
            path: "crates/example/src/lib.rs".into(),
            kind: FollowUpKind::Source,
            disposition: FollowUpDisposition::Blocking,
            confidence: FollowUpConfidence::High,
            status,
            session_id: Some("session-1".into()),
            causes: vec![
                FollowUpCause {
                    source_path: "crates/example/src/types.rs".into(),
                    source_hash: Some("hash-src-1".into()),
                    symbol: Some("Widget".into()),
                    symbol_change: Some("signature".into()),
                    reason: "Caller uses Widget".into(),
                },
                FollowUpCause {
                    source_path: "crates/example/src/other.rs".into(),
                    source_hash: None,
                    symbol: None,
                    symbol_change: None,
                    reason: "Linked target".into(),
                },
            ],
            location: FollowUpLocation {
                line: Some(42),
                column: Some(9),
                excerpt: Some("let w = Widget::new();".into()),
            },
            target_hash_at_open: Some("hash-target-0".into()),
            read_watermark_seq: 17,
            affected_at_ms: 1_700_000_000_123,
            handed_to_step: Some("step-2".into()),
            handed_from_step: Some("step-0".into()),
            dismissal: Some(FollowUpDismissal {
                reason: "Covered by sibling adapter".into(),
                decision_note: 5,
                dismissed_at: "2026-12-06T00:00:00Z".into(),
                reopened_at: Some("2026-12-06T01:00:00Z".into()),
                reopened_reason: Some("Source signature changed again".into()),
            }),
            resolved_target_hash: Some("hash-target-1".into()),
        };

        let wire = serde_json::to_value(&follow_up).unwrap();
        let decoded: StepFollowUp = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(decoded, follow_up);
        assert_eq!(serde_json::to_value(&decoded).unwrap(), wire);
    }
}

#[test]
fn step_follow_up_defaults_omitted_optional_fields() {
    let follow_up: StepFollowUp = serde_json::from_value(serde_json::json!({
        "path": "tests/smoke.rs",
        "kind": "test",
        "disposition": "shown",
        "confidence": "medium",
        "status": "open"
    }))
    .unwrap();

    assert_eq!(follow_up.session_id, None);
    assert!(follow_up.causes.is_empty());
    assert_eq!(follow_up.location, FollowUpLocation::default());
    assert_eq!(follow_up.target_hash_at_open, None);
    assert_eq!(follow_up.read_watermark_seq, 0);
    assert_eq!(follow_up.affected_at_ms, 0);
    assert_eq!(follow_up.handed_to_step, None);
    assert_eq!(follow_up.handed_from_step, None);
    assert_eq!(follow_up.dismissal, None);
    assert_eq!(follow_up.resolved_target_hash, None);

    let wire = serde_json::to_value(&follow_up).unwrap();
    let obj = wire.as_object().unwrap();
    for omitted in [
        "session_id",
        "target_hash_at_open",
        "handed_to_step",
        "handed_from_step",
        "dismissal",
        "resolved_target_hash",
    ] {
        assert!(!obj.contains_key(omitted), "unexpected key {omitted}");
    }
    assert_eq!(
        serde_json::from_value::<StepFollowUp>(wire).unwrap(),
        follow_up
    );
}

#[test]
fn legacy_step_without_owner_session_or_follow_ups_deserializes_and_omits_empty_keys() {
    let legacy_wire = serde_json::json!({
        "id": "step-legacy",
        "title": "Legacy step",
        "type": "implement",
        "status": "active",
        "estimate": null
    });
    let step: Step = serde_json::from_value(legacy_wire).unwrap();
    assert_eq!(step.owner_session_id, None);
    assert!(step.follow_ups.is_empty());

    let serialized = serde_json::to_value(&step).unwrap();
    let obj = serialized.as_object().unwrap();
    assert!(!obj.contains_key("owner_session_id"));
    assert!(!obj.contains_key("follow_ups"));
    assert_eq!(serde_json::from_value::<Step>(serialized).unwrap(), step);
}

#[test]
fn step_with_owner_session_and_follow_ups_round_trips() {
    let step = Step {
        id: "step-1".into(),
        title: "Update contracts".into(),
        step_type: StepType::Implement,
        status: StepStatus::Active,
        estimate: None,
        started_at: Some("2026-12-06T00:00:00Z".into()),
        completed_at: None,
        artifacts: Vec::new(),
        checks: Vec::new(),
        progress: Vec::new(),
        waiting_reason: None,
        decision_thread: None,
        owner_session_id: Some("session-abc".into()),
        follow_ups: vec![StepFollowUp {
            path: "docs/guide.md".into(),
            kind: FollowUpKind::Doc,
            disposition: FollowUpDisposition::Shown,
            confidence: FollowUpConfidence::Low,
            status: FollowUpStatus::LookedAt,
            session_id: None,
            causes: vec![FollowUpCause {
                source_path: "src/lib.rs".into(),
                source_hash: None,
                symbol: Some("Step".into()),
                symbol_change: None,
                reason: "Mentions Step".into(),
            }],
            location: FollowUpLocation {
                line: Some(12),
                column: None,
                excerpt: None,
            },
            target_hash_at_open: Some("h0".into()),
            read_watermark_seq: 3,
            affected_at_ms: 42,
            handed_to_step: None,
            handed_from_step: None,
            dismissal: None,
            resolved_target_hash: None,
        }],
    };

    let wire = serde_json::to_value(&step).unwrap();
    assert_eq!(wire["owner_session_id"], "session-abc");
    assert_eq!(wire["follow_ups"].as_array().unwrap().len(), 1);
    assert_eq!(serde_json::from_value::<Step>(wire).unwrap(), step);
}
