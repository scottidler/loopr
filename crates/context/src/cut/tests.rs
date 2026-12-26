use super::*;

#[test]
fn text_at_the_limit_is_whole_and_one_over_it_is_cut() {
    assert_eq!(cut("abcdef", 6, ""), "abcdef");
    assert_eq!(
        cut("abcdefg", 6, ""),
        "abc\n[... 1 of 7 characters are missing here ...]\nefg"
    );
}

#[test]
fn marker_says_how_to_see_the_rest() {
    assert_eq!(
        cut("abcd", 2, "Do this"),
        "a\n[... 2 of 4 characters are missing here. Do this ...]\nd"
    );
}

#[test]
fn text_is_cut_between_characters_not_bytes() {
    // v4 cut by byte and panicked inside of one like these.
    let text = "\u{e9}\u{65e5}\u{1f980}".repeat(3);
    let shown = cut(&text, 3, "");
    assert!(shown.starts_with("\u{e9}\n[... 6 of 9 "), "{shown}");
    assert!(shown.ends_with("\n\u{65e5}\u{1f980}"), "{shown}");
}

#[test]
fn how_to_read_depends_on_the_number_of_lines() {
    assert!(how_to_read(2).contains("`offset`"));
    assert!(how_to_read(1).contains("`cut -c`"));
}

#[test]
fn small_sizes_leave_their_room_to_the_big_ones() {
    assert_eq!(fair_shares(&[Some(90), Some(10), None, Some(50)], 100), [45, 10, 0, 45]);
    assert_eq!(fair_shares(&[Some(60), Some(40)], 100), [60, 40]);
    assert_eq!(fair_shares(&[], 100), Vec::<usize>::new());
}
