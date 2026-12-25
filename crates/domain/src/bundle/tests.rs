use super::*;

fn sample_bundle() -> Bundle {
    Bundle::new(
        WorkId::new(),
        "loopr/wk-abc12".to_string(),
        vec!["did the thing".to_string()],
    )
}

#[test]
fn model_round_trips() {
    let mut b = sample_bundle();
    b.model = Some("claude-sonnet-4-6-20260115".to_string());
    let json = serde_json::to_string(&b).unwrap();
    let back: Bundle = serde_json::from_str(&json).unwrap();
    assert_eq!(back.model.as_deref(), Some("claude-sonnet-4-6-20260115"));
}

#[test]
fn model_defaults_to_none_on_row_without_field() {
    // An old bundles.jsonl row written before model-pinning lacks the
    // `model` key; the additive `#[serde(default)]` must deserialize it
    // to None rather than (with deny_unknown_fields) failing the row.
    let b = sample_bundle();
    let mut value = serde_json::to_value(&b).unwrap();
    value.as_object_mut().unwrap().remove("model");
    assert!(value.get("model").is_none(), "precondition: model key removed");
    let back: Bundle = serde_json::from_value(value).unwrap();
    assert_eq!(back.model, None);
}

#[test]
fn new_bundle_has_no_model() {
    assert_eq!(sample_bundle().model, None);
}

#[test]
fn recorded_runs_round_trip() {
    let mut b = sample_bundle();
    b.recorded_runs = RecordedRuns {
        runs: vec![RecordedRun {
            command: "uv run pytest -q".to_string(),
            exit_code: 0,
            timed_out: false,
            output_tail: "12 passed\n".to_string(),
        }],
        dropped: 3,
    };
    let json = serde_json::to_string(&b).unwrap();
    let back: Bundle = serde_json::from_str(&json).unwrap();
    assert_eq!(back.recorded_runs, b.recorded_runs);
}

#[test]
fn row_written_before_recorded_runs_loads() {
    // Verbatim shape of a bundles.jsonl row from run 20261224-171213, claims trimmed.
    let row = r#"{"id":"bd-odax9","work_id":"wk-dzs1f","updated_at":1798161215628,"created_at":1798161215628,"branch_name":"loopr/wk-wk-dzs1f-1","paths":["database.py"],"claims":["all tests pass"],"verification":"","loc_changed":115,"noop_reason":null,"head_commit":"741b2b7e8938e3fec3ef6db2c913a62c1e1e2b70","base_commit":"48151f04e4540f3912602c86f483e0aaabef54af","force_proposed":false,"failure_reason":null,"model":"claude-sonnet-4-6","status":"proposed"}"#;
    let b: Bundle = serde_json::from_str(row).unwrap();
    assert_eq!(b.recorded_runs, RecordedRuns::default());
}

#[test]
fn row_written_before_dropped_paths_loads() {
    let mut row = serde_json::to_value(sample_bundle()).unwrap();
    row.as_object_mut().unwrap().remove("dropped_paths").unwrap();
    let b: Bundle = serde_json::from_value(row).unwrap();
    assert!(b.dropped_paths.is_empty());
}
