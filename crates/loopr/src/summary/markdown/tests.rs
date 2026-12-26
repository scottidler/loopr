use super::*;

#[test]
fn prose_that_would_open_a_block_is_escaped() {
    for (text, shown) in [
        ("# Accepted", "\\# Accepted"),
        ("  > quoted", "\\> quoted"),
        ("- item", "\\- item"),
        ("12. item", "12\\. item"),
        ("```", "\\`\\`\\`"),
        ("<h1>Accepted</h1>", "\\<h1>Accepted\\</h1>"),
        ("a\n## b\r# c", "a\\\\n## b\\\\r# c"),
        ("walks the root, 2 times.", "walks the root, 2 times."),
    ] {
        assert_eq!(inline(text), shown, "{text:?}");
    }
}

#[test]
fn a_name_stays_inside_its_code_span() {
    assert_eq!(code("tests::a"), "`tests::a`");
    assert_eq!(code("a`b``c"), "```a`b``c```");
    assert_eq!(code("`x`"), "`` `x` ``");
    assert_eq!(code("a\n# b"), "`a\\n# b`");
    assert_eq!(code(""), "(none)");
}

#[test]
fn an_edit_cannot_close_its_fence_or_leave_the_list_item() {
    let shown = edit("```\r# Accepted", "a\tb\r\n````\n");
    assert_eq!(shown, "  `````\n  -```\n  -# Accepted\n  +a\tb\n  +````\n  `````\n");
}
