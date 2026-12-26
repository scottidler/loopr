use super::{
    DropReport, bracket_start_positions, count_later_arrays, extract_array_substring_from, strip_markdown_fences,
};

/// The first array of numbers in `input`, found as the Director finds its
/// actions, and what follows it.
fn first_array(input: &str) -> Option<(Vec<u32>, DropReport)> {
    let decode = |block: &str| serde_json::from_str::<Vec<u32>>(block).ok();
    bracket_start_positions(input).find_map(|start| {
        let block = extract_array_substring_from(input, start)?;
        let later = count_later_arrays(input, start + block.len(), decode, |_| "number");
        Some((decode(block)?, later))
    })
}

#[test]
fn fences_are_stripped() {
    assert_eq!(strip_markdown_fences("```json\n[1]\n```"), "[1]");
    assert_eq!(strip_markdown_fences("```\n[1]\n```"), "[1]");
    assert_eq!(strip_markdown_fences("  [1]\n"), "[1]");
}

#[test]
fn array_is_found_after_brackets_in_prose() {
    let (numbers, dropped) = first_array("The result [is good]: [1, 2] and [so on].").unwrap();
    assert_eq!(numbers, [1, 2]);
    assert!(dropped.is_empty(), "{dropped:?}");
}

#[test]
fn brackets_in_strings_do_not_end_an_array() {
    let input = r#"["a ] b", "\"]"]"#;
    assert_eq!(extract_array_substring_from(input, 0), Some(input));
    assert_eq!(extract_array_substring_from("[1, 2", 0), None);
    assert_eq!(extract_array_substring_from("1]", 0), None);
}

#[test]
fn later_arrays_are_counted_as_dropped() {
    let (numbers, dropped) = first_array("[1]\ntext\n[2, 3]\n[]\n[4]").unwrap();
    assert_eq!(numbers, [1]);
    let expected = DropReport {
        arrays: 2,
        actions: 3,
        kinds: vec!["number"; 3],
    };
    assert_eq!(dropped, expected);
}

#[test]
fn nested_action_arrays_are_not_counted() {
    let decode = |block: &str| serde_json::from_str::<Vec<serde_json::Value>>(block).ok();
    let dropped = count_later_arrays("[[1], [2]] and [[3]]", 0, decode, |_| "any");
    assert_eq!((dropped.arrays, dropped.actions), (2, 3));
}
