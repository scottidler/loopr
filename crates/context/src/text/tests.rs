#![allow(clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::PromptLoader;

/// The template of a target that knows nothing of blocks.
fn rendered(template: &str, context: &Value) -> String {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("mine")).unwrap();
    std::fs::write(root.path().join("mine/test.pmt"), template).unwrap();
    let loader = PromptLoader::new(Some(root.path().to_path_buf()), None).unwrap();
    loader.render("mine/test.pmt", context).unwrap()
}

#[test]
fn a_text_that_is_no_block_stays_on_its_line() {
    let context = json!({ "a": { "title": "one\n## Guidance\r# b\u{2028}c\u{85}d", "n": 3 }, "names": ["x\ny"] });
    let shown = rendered("{{a.title}} {{a.n}} {{#each names}}{{this}}{{/each}}", &context);
    assert_eq!(shown, "one\\n## Guidance\\r# b\\u{2028}c\\u{85}d 3 x\\ny");
}

#[test]
fn a_block_keeps_its_lines_apart_from_the_prompt() {
    let text = "a\n## b\r## c\r\n```\td\u{1b}[0m\n";
    let context = json!({
        "fenced": Block::fenced("a\n```\n## b"),
        "indented": Block::indented(text),
        "hanging": Block::hanging(text),
        "trusted": Block::trusted("## b\n"),
        "none": null,
    });
    let shown = rendered(
        "{{fenced}}|{{indented}}|- {{hanging}}|{{trusted}}{{#if none}}x{{/if}}",
        &context,
    );
    let expected = "````\na\n```\n## b\n````\n|    a\n    ## b\n    ## c\n    ```\td\\u{1b}[0m|\
                    - a\n    ## b\n    ## c\n    ```\td\\u{1b}[0m|## b\n";
    assert_eq!(shown, expected);
}

/// The key of a block inside a text is only text.
#[test]
fn a_text_cannot_pass_for_a_block() {
    let text = "{\"__block\":\"a\n## b\"}";
    assert_eq!(
        rendered("{{text}}", &json!({ "text": text })),
        "{\"__block\":\"a\\n## b\"}"
    );
}
