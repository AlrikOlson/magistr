use super::*;

fn capabilities_with_append(append: Option<bool>) -> AgentCapabilities {
    let Some(append) = append else {
        return AgentCapabilities::new();
    };
    let mut meta = Meta::new();
    meta.insert(
        "antigravity".to_owned(),
        serde_json::json!({
            "systemPrompt": {
                "append": append,
            }
        }),
    );
    AgentCapabilities::new().meta(meta)
}

fn meta_from_value(value: serde_json::Value) -> Meta {
    serde_json::from_value(value).expect("valid meta object")
}

#[test]
fn appends_antigravity_system_prompt_when_advertised_and_preserves_existing_keys() {
    let input = meta_from_value(serde_json::json!({
        "custom": "keep",
        "magistr": {
            "session": {
                "model": "pro",
                "system_prompt": "Follow repository rules."
            }
        },
        "antigravity": {
            "otherFlag": true,
            "systemPrompt": {
                "existing": 42
            }
        }
    }));

    let result = effective_session_meta(Some(&input), &capabilities_with_append(Some(true)))
        .expect("meta present");

    assert_eq!(result["custom"], "keep");
    assert_eq!(result["magistr"]["session"]["model"], "pro");
    assert_eq!(
        result["magistr"]["session"]["system_prompt"],
        "Follow repository rules."
    );
    assert_eq!(result["antigravity"]["otherFlag"], true);
    assert_eq!(result["antigravity"]["systemPrompt"]["existing"], 42);
    assert_eq!(
        result["antigravity"]["systemPrompt"]["append"],
        "Follow repository rules."
    );
}

#[test]
fn leaves_session_meta_unchanged_when_capability_is_absent_or_false() {
    let input = meta_from_value(serde_json::json!({
        "magistr": {
            "session": {
                "system_prompt": "Follow repository rules."
            }
        }
    }));

    for append in [None, Some(false)] {
        let result = effective_session_meta(Some(&input), &capabilities_with_append(append));
        assert_eq!(result.as_ref(), Some(&input));
        assert!(result.expect("meta").get("antigravity").is_none());
    }
}

#[test]
fn leaves_session_meta_unchanged_when_system_prompt_is_missing_or_empty() {
    let caps = capabilities_with_append(Some(true));
    assert_eq!(effective_session_meta(None, &caps), None);

    let without_prompt = meta_from_value(serde_json::json!({
        "magistr": { "session": { "model": "pro" } }
    }));
    let result = effective_session_meta(Some(&without_prompt), &caps);
    assert_eq!(result.as_ref(), Some(&without_prompt));
    assert!(result.expect("meta").get("antigravity").is_none());

    let empty_prompt = meta_from_value(serde_json::json!({
        "magistr": { "session": { "system_prompt": "" } }
    }));
    let result = effective_session_meta(Some(&empty_prompt), &caps);
    assert_eq!(result.as_ref(), Some(&empty_prompt));
    assert!(result.expect("meta").get("antigravity").is_none());
}
