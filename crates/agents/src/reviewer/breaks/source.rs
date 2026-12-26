//! Enough of a lexer to tell code from comments and literals: for "does this
//! edit change any code", "is this Rust test code" and the names of tests.
//!
//! In doubt it says "no code changed": that refuses an edit, while the other
//! way a changed comment could brand a good test as weak.

use std::ops::Range;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Language {
    Rust,
    Python,
    Go,
    /// And TypeScript.
    JavaScript,
    /// Only whole-line comments with `#` or `//` are known there.
    Other,
}

impl Language {
    pub(super) fn of(file: &str) -> Self {
        match Path::new(file).extension().and_then(|e| e.to_str()) {
            Some("rs") => Self::Rust,
            Some("py" | "pyi") => Self::Python,
            Some("go") => Self::Go,
            Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts") => Self::JavaScript,
            _ => Self::Other,
        }
    }
}

/// True when the two texts differ in comments and white space at most.
pub(super) fn same_code(language: Language, a: &str, b: &str) -> bool {
    code_of(language, a) == code_of(language, b)
}

fn code_of(language: Language, text: &str) -> Vec<String> {
    match language {
        Language::Other => text
            .lines()
            .map(str::trim_end)
            .filter(|line| !matches!(line.trim_start(), l if l.is_empty() || l.starts_with('#') || l.starts_with("//")))
            .map(str::to_string)
            .collect(),
        Language::Python => python_lines(text),
        _ => {
            let mut code = Squeezed::default();
            for (kind, range) in pieces(language, text) {
                match kind {
                    Kind::Code => code.push_code(&text[range]),
                    Kind::Literal => code.push_literal(&text[range]),
                    Kind::Comment => code.gap = true,
                }
            }
            vec![code.text]
        }
    }
}

/// Code whose white space is gone, except where it parts two words.
#[derive(Default)]
struct Squeezed {
    text: String,
    gap: bool,
}

impl Squeezed {
    fn push_code(&mut self, code: &str) {
        for c in code.chars() {
            if c.is_whitespace() {
                self.gap = true;
            } else {
                self.part_words(c);
                self.text.push(c);
            }
        }
    }

    fn push_literal(&mut self, literal: &str) {
        if let Some(first) = literal.chars().next() {
            self.part_words(first);
        }
        self.text.push_str(literal);
    }

    fn part_words(&mut self, next: char) {
        if std::mem::take(&mut self.gap) && is_word(next) && self.text.chars().next_back().is_some_and(is_word) {
            self.text.push(' ');
        }
    }
}

/// One entry per logical line, behind its depth of indentation. A line that is
/// nothing but a string, such as a docstring, is left out.
fn python_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut indents = vec![0];
    let mut line = PythonLine::default();
    let mut brackets = 0usize;
    for (kind, range) in pieces(Language::Python, text) {
        match kind {
            Kind::Comment => line.code.gap = true,
            Kind::Literal => {
                line.has_literal = true;
                line.code.push_literal(&text[range]);
            }
            Kind::Code => {
                let mut chars = text[range].chars().peekable();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' if chars.peek() == Some(&'\n') => {
                            chars.next();
                            line.code.gap = true;
                            continue;
                        }
                        '\n' if brackets == 0 => {
                            std::mem::take(&mut line).end(&mut indents, &mut lines);
                            continue;
                        }
                        '(' | '[' | '{' => brackets += 1,
                        ')' | ']' | '}' => brackets = brackets.saturating_sub(1),
                        ' ' if line.is_empty() => line.width += 1,
                        '\t' if line.is_empty() => line.width = line.width / 8 * 8 + 8,
                        _ => {}
                    }
                    if !c.is_whitespace() {
                        line.other_code.push(c);
                    }
                    line.code.push_code(c.encode_utf8(&mut [0; 4]));
                }
            }
        }
    }
    line.end(&mut indents, &mut lines);
    lines
}

#[derive(Default)]
struct PythonLine {
    width: usize,
    code: Squeezed,
    /// Without the literals.
    other_code: String,
    has_literal: bool,
}

impl PythonLine {
    fn is_empty(&self) -> bool {
        self.code.text.is_empty()
    }

    fn end(self, indents: &mut Vec<usize>, lines: &mut Vec<String>) {
        let is_docstring = self.has_literal && self.other_code.chars().all(|c| "rRuUbB".contains(c));
        if self.is_empty() || is_docstring {
            return;
        }
        while indents.last().is_some_and(|&outer| outer > self.width) {
            indents.pop();
        }
        if indents.last() != Some(&self.width) {
            indents.push(self.width);
        }
        lines.push(format!("{}:{}", indents.len(), self.code.text));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Code,
    Comment,
    Literal,
}

/// `text` cut into code, comments and literals, with nothing left out.
fn pieces(language: Language, text: &str) -> Vec<(Kind, Range<usize>)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let (mut code_from, mut at) = (0, 0);
    while at < bytes.len() {
        let Some((kind, end)) = opaque(language, bytes, at) else {
            at += 1;
            continue;
        };
        if code_from < at {
            found.push((Kind::Code, code_from..at));
        }
        found.push((kind, at..end));
        at = end;
        code_from = end;
    }
    if code_from < bytes.len() {
        found.push((Kind::Code, code_from..bytes.len()));
    }
    found
}

/// The comment or literal that opens at `at`, and where it ends. Both ends are
/// next to an ASCII byte or at the end, so they are character boundaries.
fn opaque(language: Language, bytes: &[u8], at: usize) -> Option<(Kind, usize)> {
    let rest = &bytes[at..];
    let line_end = || rest.iter().position(|&b| b == b'\n').map_or(bytes.len(), |n| at + n);
    if language == Language::Python {
        return match rest[0] {
            b'#' => Some((Kind::Comment, line_end())),
            b'"' | b'\'' => {
                let quote = rest[0];
                let end = if rest.starts_with(&[quote; 3]) {
                    find(bytes, at + 3, &[quote; 3], true)
                } else {
                    closing_quote(bytes, at + 1, quote, true)
                };
                Some((Kind::Literal, end))
            }
            _ => None,
        };
    }
    if rest.starts_with(b"//") {
        return Some((Kind::Comment, line_end()));
    }
    if rest.starts_with(b"/*") {
        return Some((Kind::Comment, block_comment_end(bytes, at, language == Language::Rust)));
    }
    let end = match (language, rest[0]) {
        (Language::Rust, b'"') => closing_quote(bytes, at + 1, b'"', false),
        (Language::Rust, b'r') if !(at > 0 && is_word_byte(bytes[at - 1]) && !after_raw_prefix(bytes, at)) => {
            let hashes = rest[1..].iter().take_while(|&&b| b == b'#').count();
            if rest.get(1 + hashes) != Some(&b'"') {
                return None;
            }
            let mut close = vec![b'"'];
            close.resize(1 + hashes, b'#');
            find(bytes, at + 2 + hashes, &close, false)
        }
        (Language::Rust, b'\'') => rust_char_end(bytes, at)?,
        (Language::Go, b'`') => find(bytes, at + 1, b"`", false),
        (Language::JavaScript, b'`') => template_end(bytes, at + 1),
        (Language::Go | Language::JavaScript, quote @ (b'"' | b'\'')) => closing_quote(bytes, at + 1, quote, true),
        (Language::JavaScript, b'/') if regex_can_start(bytes, at) => regex_end(bytes, at + 1)?,
        _ => return None,
    };
    Some((Kind::Literal, end))
}

/// The `b` or `c` of `br"..."` stands before this `r`, and no word before it.
fn after_raw_prefix(bytes: &[u8], at: usize) -> bool {
    matches!(bytes[at - 1], b'b' | b'c') && !(at > 1 && is_word_byte(bytes[at - 2]))
}

/// The index after `close`, looked for from `from`.
fn find(bytes: &[u8], from: usize, close: &[u8], escapes: bool) -> usize {
    let mut at = from;
    while at < bytes.len() {
        if escapes && bytes[at] == b'\\' {
            at += 2;
        } else if bytes[at..].starts_with(close) {
            return at + close.len();
        } else {
            at += 1;
        }
    }
    bytes.len()
}

/// Like `find` for one quote. With `one_line`, an unclosed string ends with
/// its line, so that an apostrophe in JSX text does not swallow the file.
fn closing_quote(bytes: &[u8], from: usize, quote: u8, one_line: bool) -> usize {
    let mut at = from;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'\n' if one_line => return at,
            b if b == quote => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

fn block_comment_end(bytes: &[u8], from: usize, nested: bool) -> usize {
    let (mut at, mut depth) = (from + 2, 1);
    while at < bytes.len() {
        if bytes[at..].starts_with(b"*/") {
            at += 2;
            depth -= 1;
            if depth == 0 {
                return at;
            }
        } else if nested && bytes[at..].starts_with(b"/*") {
            at += 2;
            depth += 1;
        } else {
            at += 1;
        }
    }
    bytes.len()
}

/// `None` for a lifetime.
fn rust_char_end(bytes: &[u8], at: usize) -> Option<usize> {
    let first = *bytes.get(at + 1)?;
    if first == b'\\' {
        return Some(closing_quote(bytes, at + 1, b'\'', true));
    }
    let width = match first {
        0..0x80 => 1,
        0x80..0xe0 => 2,
        0xe0..0xf0 => 3,
        _ => 4,
    };
    (bytes.get(at + 1 + width) == Some(&b'\'')).then_some(at + 2 + width)
}

/// The end of a template string, past the code in its `${}`.
fn template_end(bytes: &[u8], from: usize) -> usize {
    let mut at = from;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'`' => return at + 1,
            b'$' if bytes.get(at + 1) == Some(&b'{') => {
                let mut depth = 1;
                at += 2;
                while at < bytes.len() && depth > 0 {
                    at = match bytes[at] {
                        b'`' => template_end(bytes, at + 1),
                        quote @ (b'"' | b'\'') => closing_quote(bytes, at + 1, quote, true).max(at + 1),
                        b => {
                            depth += i32::from(b == b'{') - i32::from(b == b'}');
                            at + 1
                        }
                    };
                }
            }
            _ => at += 1,
        }
    }
    bytes.len()
}

/// A `/` after an operator or a keyword opens a regex, after a value it divides.
/// `<` and `}` are left out: `</div>` and `} />` are JSX.
fn regex_can_start(bytes: &[u8], at: usize) -> bool {
    let before = bytes[..at].trim_ascii_end();
    let Some(&last) = before.last() else {
        return true;
    };
    if !is_word_byte(last) {
        return b"(,=:[!&|?{;+-*%~^>".contains(&last);
    }
    let word = before.iter().rposition(|&b| !is_word_byte(b)).map_or(0, |n| n + 1);
    [
        &b"return"[..],
        b"typeof",
        b"case",
        b"in",
        b"of",
        b"void",
        b"delete",
        b"throw",
        b"else",
        b"do",
    ]
    .contains(&&before[word..])
}

/// `None` when the line ends first: then it was no regex.
fn regex_end(bytes: &[u8], from: usize) -> Option<usize> {
    let (mut at, mut in_class) = (from, false);
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b'\n' => return None,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

pub(super) fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || b >= 0x80
}

/// Code whose comments and literals are filled with spaces, at the same offsets.
pub(super) struct Blanked {
    pub(super) code: Vec<u8>,
    literals: Vec<Range<usize>>,
}

impl Blanked {
    pub(super) fn new(language: Language, text: &str) -> Self {
        let mut code = text.as_bytes().to_vec();
        let mut literals = Vec::new();
        for (kind, range) in pieces(language, text) {
            match kind {
                Kind::Code => continue,
                Kind::Literal => literals.push(range.clone()),
                Kind::Comment => {}
            }
            code[range].fill(b' ');
        }
        Self { code, literals }
    }

    /// The literal after `at`, when no code stands before it.
    pub(super) fn literal_after(&self, at: usize) -> Option<Range<usize>> {
        let next = self.literals.partition_point(|literal| literal.start < at);
        let literal = self.literals.get(next)?.clone();
        self.code[at..literal.start]
            .iter()
            .all(u8::is_ascii_whitespace)
            .then_some(literal)
    }
}

/// True when any of `edit` lies in an item under `#[cfg(test)]` or `#[test]`.
pub(super) fn in_rust_test_code(text: &str, edit: Range<usize>) -> bool {
    rust_test_code(text)
        .iter()
        .any(|test| edit.start < test.end && test.start < edit.end)
}

/// `text` without the items under `#[cfg(test)]` or `#[test]`. Other languages
/// have no test code that can be told apart, so nothing is cut there.
pub(super) fn without_test_code(language: Language, text: &str) -> String {
    let mut rest = String::with_capacity(text.len());
    let mut at = 0;
    if language == Language::Rust {
        for test in rust_test_code(text) {
            // An item can lie in another one.
            if test.start >= at {
                rest.push_str(&text[at..test.start]);
                at = test.end;
            }
        }
    }
    rest.push_str(&text[at..]);
    rest
}

/// Each item under such an attribute, with the attribute, by its start.
fn rust_test_code(text: &str) -> Vec<Range<usize>> {
    let code = Blanked::new(Language::Rust, text).code;
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(next) = code[at..].iter().position(|&b| b == b'#') {
        let start = at + next;
        at = start + 1;
        if let Some((attribute, inner, end)) = attribute(&code, start)
            && is_test_attribute(&attribute)
        {
            found.push(start..if inner { code.len() } else { item_end(&code, end) });
        }
    }
    found
}

/// The text between the brackets of the attribute at `at` without white space,
/// whether it is an inner one (`#![...]`), and where it ends.
pub(super) fn attribute(code: &[u8], at: usize) -> Option<(String, bool, usize)> {
    let mut open = skip_space(code, at + 1);
    let inner = code.get(open) == Some(&b'!');
    if inner {
        open = skip_space(code, open + 1);
    }
    if code.get(open) != Some(&b'[') {
        return None;
    }
    let end = group_end(code, open);
    let text = String::from_utf8_lossy(code.get(open + 1..end - 1)?);
    Some((text.split_whitespace().collect(), inner, end))
}

/// `cfg(test)`, `cfg(all(test, unix))`, `test`, `tokio::test`, `rstest`, but not
/// `cfg(not(test))`.
pub(super) fn is_test_attribute(attribute: &str) -> bool {
    let (path, arguments) = attribute.split_at(attribute.find(['(', '=']).unwrap_or(attribute.len()));
    if path != "cfg" {
        return path.rsplit("::").next().is_some_and(|name| name.contains("test"));
    }
    let mut asked = arguments.to_string();
    while let Some(at) = asked.find("not(") {
        let end = group_end(asked.as_bytes(), at + 3);
        asked.replace_range(at..end, "");
    }
    asked.split(|c: char| !is_word(c)).any(|word| word == "test")
}

/// The index after the item at `from`: its body, or the `;` or `,` that ends it.
fn item_end(code: &[u8], from: usize) -> usize {
    let mut at = skip_space(code, from);
    while code.get(at) == Some(&b'#') {
        match attribute(code, at) {
            Some((_, _, end)) => at = skip_space(code, end),
            None => break,
        }
    }
    // A field or variant ends at a comma. An item can have some before its body.
    let word_end = code[at..]
        .iter()
        .position(|&b| !is_word_byte(b))
        .map_or(code.len(), |n| at + n);
    let is_item = matches!(
        &code[at..word_end],
        b"pub"
            | b"fn"
            | b"mod"
            | b"impl"
            | b"struct"
            | b"enum"
            | b"union"
            | b"trait"
            | b"type"
            | b"const"
            | b"static"
            | b"use"
            | b"unsafe"
            | b"async"
            | b"extern"
            | b"macro_rules"
            | b"let"
    ) && code.get(skip_space(code, word_end)) != Some(&b':');
    while at < code.len() {
        match code[at] {
            b'{' => return group_end(code, at),
            b'(' | b'[' => at = group_end(code, at),
            b';' => return at + 1,
            b',' if !is_item => return at + 1,
            b')' | b']' | b'}' => return at,
            _ => at += 1,
        }
    }
    code.len()
}

/// The index after the bracket that closes the one at `open`.
pub(super) fn group_end(code: &[u8], open: usize) -> usize {
    let mut depth = 0;
    for (at, b) in code.iter().enumerate().skip(open) {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            _ => {}
        }
    }
    code.len()
}

pub(super) fn skip_space(code: &[u8], from: usize) -> usize {
    code[from.min(code.len())..]
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(code.len(), |n| from + n)
}

#[cfg(test)]
mod tests;
