use super::{is_about_the_phase, label_value, value_of};

#[test]
fn a_label_is_read_with_and_without_bold() {
    for line in ["**Model:** opus", "**Model**: opus", "Model: opus"] {
        assert_eq!(label_value(line), Some(("model".to_string(), "opus")), "{line}");
    }
    let two_labels = label_value("**Model:** opus. **Stores:** code.");
    assert_eq!(two_labels, Some(("model".to_string(), "opus.")));
    assert_eq!(label_value("Build the parser"), None);
}

#[test]
fn a_colon_in_a_wrapped_sentence_is_no_label() {
    assert_eq!(value_of("**Part:** 1\n**Model:** opus", &["model"]), Some("opus"));
    assert_eq!(value_of("The page shows the\nrepo: its name", &["repo"]), None);
}

#[test]
fn only_known_labels_are_about_the_phase() {
    assert!(is_about_the_phase("**Part:** Part 5: A planning doc as input"));
    assert!(!is_about_the_phase("**Rename:** `a` to `b` in every file"));
}
