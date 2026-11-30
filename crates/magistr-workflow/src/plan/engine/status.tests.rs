use super::*;

#[test]
fn continuation_is_bound_to_plan_and_filters() {
    let mut engine = PlanEngine::new("test".into());
    for i in 0..65 {
        engine
            .add_task(
                format!("id-{i}"),
                "Road survey".into(),
                TaskStatus::ToDo,
                1,
                String::new(),
                vec![],
                vec![],
                false,
            )
            .unwrap();
    }
    let query = StatusQuery {
        query: Some("survey".into()),
        ..Default::default()
    };
    let page = query.page(engine.plan()).unwrap();
    let next = page.next.unwrap();
    let last = next.page(engine.plan()).unwrap();
    assert_eq!(last.rows.len(), 5);
    assert!(last.next.is_none());
    let changed = StatusQuery {
        query: Some("road".into()),
        ..next.clone()
    };
    assert!(changed.page(engine.plan()).is_err());
    engine.set_status("id-0", TaskStatus::InProgress).unwrap();
    assert!(next.page(engine.plan()).is_err());
}

#[test]
fn filters_apply_together_and_can_select_finished_work() {
    let mut engine = PlanEngine::new("test".into());
    engine
        .add_task(
            "id".into(),
            "Old task".into(),
            TaskStatus::Retired,
            0,
            "Änderung (v2)".into(),
            vec![],
            vec![],
            false,
        )
        .unwrap();
    let mut plan = engine.plan().clone();
    plan.tasks[0].feature = Some("town".into());
    let mut query = StatusQuery {
        query: Some("änderung (v2)".into()),
        feature: Some("town".into()),
        ..Default::default()
    };
    assert_eq!(query.page(&plan).unwrap().total, 0);
    query.status = Some("retired".into());
    assert_eq!(
        query.page(&plan).unwrap().rows[0]["excerpt"],
        "Änderung (v2)"
    );
    query.feature = Some("elsewhere".into());
    assert_eq!(query.page(&plan).unwrap().total, 0);
    query.status = Some("unknown".into());
    assert!(query.page(&plan).is_err());
}
