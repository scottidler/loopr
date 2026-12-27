use super::{extract_array_substring_from, object_arrays, strip_markdown_fences};

#[test]
fn fences_are_stripped() {
    assert_eq!(strip_markdown_fences("```json\n[1]\n```"), "[1]");
    assert_eq!(strip_markdown_fences("```\n[1]\n```"), "[1]");
    assert_eq!(strip_markdown_fences("  [1]\n"), "[1]");
}

#[test]
fn object_arrays_are_found_after_other_brackets() {
    let input = "The result [is good] and [] is empty: [{\"a\": 1}, {}] and [ {\"b\": 2} ].";
    assert_eq!(object_arrays(input), ["[{\"a\": 1}, {}]", "[ {\"b\": 2} ]"]);
    assert!(object_arrays("[1] [so on] []").is_empty());
}

#[test]
fn an_array_inside_another_is_not_found_on_its_own() {
    assert_eq!(object_arrays(r#"[{"a": [{"b": 1}]}]"#), [r#"[{"a": [{"b": 1}]}]"#]);
    assert_eq!(object_arrays(r#"[{"a": [{"b": 1}]"#), [r#"[{"a": [{"b": 1}]"#]);
}

#[test]
fn brackets_in_strings_do_not_end_an_array() {
    let input = r#"["a ] b", "\"]"]"#;
    assert_eq!(extract_array_substring_from(input, 0), Some(input));
    assert_eq!(extract_array_substring_from("[1, 2", 0), None);
    assert_eq!(extract_array_substring_from("1]", 0), None);
}
