use super::{is_about_the_phase, is_short_note, label_value, values_of};

fn values<'a>(text: &'a str, labels: &[&str]) -> Vec<&'a str> {
    values_of(text, labels).collect()
}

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
    assert_eq!(values("**Part:** 1\n**Model:** opus", &["model"]), ["opus"]);
    assert_eq!(values("The page shows the\nrepo: its name", &["repo"]), [""; 0]);
}

#[test]
fn each_label_of_a_line_is_read() {
    let text = "**Model:** opus **Repo:** acme/till\n**Repo:** acme/shop";
    assert_eq!(values(text, &["repo"]), ["acme/till", "acme/shop"]);
    assert_eq!(values("- a **bold** word: x", &["repo"]), [""; 0]);
}

#[test]
fn only_a_known_label_with_a_few_words_is_a_note() {
    assert!(is_short_note("**Effort:** one day"));
    for line in [
        "**Task:** Remove secrets.",
        "**Status:** 200 for every page that exists",
        "Remove it",
    ] {
        assert!(!is_short_note(line), "{line}");
    }
}

#[test]
fn only_known_labels_are_about_the_phase() {
    assert!(is_about_the_phase("**Part:** Part 5: A planning doc as input"));
    assert!(!is_about_the_phase("**Rename:** `a` to `b` in every file"));
}
