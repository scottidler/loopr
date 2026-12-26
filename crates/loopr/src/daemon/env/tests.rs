use super::removed_from_validation;

#[test]
fn validation_loses_secrets_and_the_configured_key() {
    let vars = ["PATH", "ANTHROPIC_API_KEY", "HOME", "DB_PASSWORD"].map(str::to_string);
    let removed = removed_from_validation(vars.into_iter(), "MY_MODEL_KEY");
    assert_eq!(removed, ["ANTHROPIC_API_KEY", "DB_PASSWORD", "MY_MODEL_KEY"]);
}
