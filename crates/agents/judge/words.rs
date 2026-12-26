//! Reads what a reviewer wrote by the order of its words, not by keywords
//! alone. The live tests of the reviewer share it.

/// Lower-case words without markdown or punctuation, with "." for the end of a
/// sentence.
pub fn words(text: &str) -> Vec<String> {
    let text = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .replace("in memory", "in-memory")
        .replace("symbolic link", "symlink");
    let mut words = Vec::new();
    for raw in text.split(|c: char| !(c.is_alphanumeric() || "_.'-;!?".contains(c))) {
        let word = raw.trim_matches(['.', '\'', '-', ';', '!', '?']);
        if !word.is_empty() {
            words.push(word.to_string());
        }
        if raw.trim_end_matches('\'').ends_with(['.', ';', '!', '?']) {
            words.push(".".to_string());
        }
    }
    words
}

/// True when words of these kinds come in this order with only filler between.
pub fn follows(words: &[String], kinds: &[fn(&str) -> bool], is_filler: fn(&str) -> bool) -> bool {
    (0..words.len()).any(|start| {
        let mut next = 0;
        for word in &words[start..] {
            if kinds[next](word) {
                next += 1;
                if next == kinds.len() {
                    return true;
                }
            } else if next == 0 || !is_filler(word) {
                return false;
            }
        }
        false
    })
}

pub fn starts_with_any(word: &str, stems: &[&str]) -> bool {
    stems.iter().any(|stem| word.starts_with(stem))
}
