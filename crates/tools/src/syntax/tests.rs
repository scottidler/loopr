use super::*;

fn new(name: &str, text: &str) -> Option<String> {
    note(Path::new(name), &Before::Nothing, text.as_bytes())
}

fn changed(name: &str, before: &str, after: &str) -> Option<String> {
    note(Path::new(name), &Before::Text(before.into()), after.as_bytes())
}

const BROKEN: [(&str, &str, &str); 5] = [
    ("a/package.json", "{\n  \"a\": 1\n  \"b\": 2\n}", "line 3"),
    ("a.yaml", "a: 1\nb: [1, 2\nc: 3\n", "line 3"),
    ("a.YML", "a: b: c\n", "line 1"),
    ("a.toml", "[a]\nb = 1\nc = \n", "line 3"),
    ("b.toml", "a = 1\na = 2\n", "duplicate key at line 2"),
];

#[test]
fn a_new_file_that_does_not_parse_gets_the_error_with_its_line() {
    for (name, text, says) in BROKEN {
        let note = new(name, text).unwrap_or_else(|| panic!("{name}"));
        assert!(note.contains(says) && !note.contains('\n'), "{name}: {note}");
        assert!(note.starts_with("this file does not parse as "), "{note}");
    }
    let note = note(Path::new("a.json"), &Before::Nothing, b"{\n\"a\": \"\xff\"}").unwrap();
    assert!(note.contains("not UTF-8 at line 2"), "{note}");
}

#[test]
fn only_a_file_that_was_fine_before_gets_a_note() {
    for (name, text, _) in BROKEN {
        let fine = if name.ends_with(".json") { "{}" } else { "" };
        assert!(changed(name, fine, text).is_some(), "{name}");
        assert_eq!(changed(name, text, &format!("{text}\n")), None, "{name}");
        assert_eq!(note(Path::new(name), &Before::Unknown, text.as_bytes()), None, "{name}");
        assert_eq!(changed(name, text, fine), None, "{name}");
    }
}

#[test]
fn a_file_that_parses_and_one_of_another_kind_get_none() {
    for (name, text) in [
        ("a.json", "{\"a\": [1, null]}"),
        ("a.yaml", "a: 1\n---\nb: 2\n---\n- c\n"),
        ("a.yaml", ""),
        ("a.yaml", "a: &x {b: 1}\nc: *x\nd: !Ref e\n"),
        ("a.toml", ""),
        ("a.toml", "[[a]]\nb = 1\n[[a]]\nb = 2024-01-01\n"),
        ("a.rs", "{"),
        ("json", "{"),
        ("a.jsonc", "{"),
    ] {
        assert_eq!(new(name, text), None, "{name}: {text}");
    }
}

#[test]
fn the_second_document_of_a_file_is_read_too() {
    let note = new("a.yaml", "a: 1\n---\nb: [1\n---\nc: 1\n").unwrap();
    assert!(note.contains("line"), "{note}");
}

#[test]
fn a_template_is_no_config() {
    for (name, text) in [
        (
            "templates/a.yaml",
            "a: {{ .Values.a }}\n{{- if .Values.b }}\nb: 1\n{{- end }}\n",
        ),
        ("a.json", "{\"a\": {{ a | tojson }}}"),
        ("a.toml", "a = {{a}}\n"),
        ("a.yml", "{% if a %}\na: [\n{% endif %}\n"),
        ("a.yml", "a: <%= b %>\n  c: [\n"),
    ] {
        assert_eq!(new(name, text), None, "{name}");
    }
    // `${{ }}` is plain text to the parser, and `{{` without an expression is a slip.
    assert!(new(".github/a.yml", "a: ${{ b.c }}\nd: [1\n").is_some());
    assert!(new("a.json", "{{\"a\": {\"b\": 1}}").is_some());
}

#[test]
fn json_with_comments_gets_a_milder_note_and_only_once() {
    let commented = "{\n  // why\n  \"a\": \"// no \\\" comment\", /* b */\n  \"c\": [1, 2,],\n}\n";
    let mild = new("tsconfig.json", commented).unwrap();
    assert!(
        mild.starts_with("this file is JSON only with comments") && mild.contains("line 2"),
        "{mild}"
    );
    let longer = commented.replace("[1, 2,]", "[1, 2, 3,]");
    assert_eq!(changed("tsconfig.json", commented, &longer), None);
    let broken = commented.replace("[1, 2,]", "[1, 2");
    let note = changed("tsconfig.json", commented, &broken).unwrap();
    assert!(note.starts_with("this file does not parse as JSON"), "{note}");
    assert!(changed("package.json", "{}", commented).is_some());
}

#[test]
fn a_very_long_file_and_a_very_deep_one_are_left_alone() {
    let long = "[".repeat(MAX_BYTES + 1);
    assert_eq!(new("a.json", &long), None);
    assert_eq!(changed("a.json", &long, "["), None, "nobody read the old one");
    assert!(new("a.json", &long[1..]).is_some());
    for (name, text) in [
        ("a.yaml", format!("{}{}", "[".repeat(5000), "]".repeat(5000))),
        ("a.toml", format!("a = {}{}", "[".repeat(5000), "]".repeat(5000))),
        ("a.json", format!("{}{}", "[".repeat(5000), "]".repeat(5000))),
    ] {
        assert_eq!(new(name, &text), None, "{name}");
    }
}
