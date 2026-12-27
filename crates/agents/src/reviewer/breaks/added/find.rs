//! The test definitions in one file, with the patterns of `plan-bite`, on code
//! whose comments and strings are blanked.
//!
//! Narrower than `plan-bite` where a wrong find would send good work back: a
//! function `test_*` outside of Python's test files counts only in a test case
//! class, and Go's `TestMain` is no test.

use std::hash::{Hash, Hasher};
use std::ops::Range;

use super::super::paths::is_test_file;
use super::super::source::{Blanked, Language, attribute, group_end, is_test_attribute, is_word_byte, skip_space};

/// Equal to another one with the same scope and name, whatever it does.
#[derive(Debug, Clone)]
pub(super) struct Test {
    /// Its modules, classes or suites, the outer one first.
    pub(super) scope: Vec<String>,
    pub(super) name: String,
    /// All of it, as it stands in the file.
    pub(super) text: String,
}

impl PartialEq for Test {
    fn eq(&self, other: &Self) -> bool {
        (&self.scope, &self.name) == (&other.scope, &other.name)
    }
}

impl Eq for Test {}

impl Hash for Test {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.scope, &self.name).hash(state);
    }
}

impl Test {
    pub(super) fn full_name(&self, language: Language) -> String {
        let separator = if language == Language::JavaScript { " > " } else { "::" };
        let mut parts = self.scope.clone();
        parts.push(self.name.clone());
        parts.join(separator)
    }
}

#[derive(Debug, Default)]
pub(super) struct Found {
    pub(super) tests: Vec<Test>,
    /// Test calls in JavaScript whose title is no plain string.
    pub(super) unnamed: usize,
}

pub(super) fn find(path: &str, text: &str) -> Found {
    let language = Language::of(path);
    let file = Blanked::new(language, text);
    let tests = match language {
        Language::Rust => rust(text, &file.code),
        Language::Python => python(text, &file.code, is_test_file(path)),
        Language::Go if path.ends_with("_test.go") => go(text, &file.code),
        Language::JavaScript => return javascript(text, &file, is_test_file(path)),
        Language::Go | Language::Other => Vec::new(),
    };
    Found { tests, unnamed: 0 }
}

/// The word at `at`, empty when there is none.
fn word(code: &[u8], at: usize) -> &str {
    let rest = code.get(at..).unwrap_or_default();
    let len = rest.iter().position(|&b| !is_word_byte(b)).unwrap_or(rest.len());
    std::str::from_utf8(&rest[..len]).unwrap_or_default()
}

/// Where each word of `code` starts.
fn words(code: &[u8]) -> impl Iterator<Item = usize> + '_ {
    (0..code.len()).filter(|&at| is_word_byte(code[at]) && (at == 0 || !is_word_byte(code[at - 1])))
}

/// The names of the scopes around `at`. They are sorted by their start.
fn around(scopes: &[(Range<usize>, String)], at: usize) -> Vec<String> {
    let around = scopes.iter().filter(|(range, _)| range.contains(&at));
    around.map(|(_, name)| name.clone()).collect()
}

/// `text` from `start` to the end of the first block after `at`.
fn with_block(text: &str, code: &[u8], start: usize, at: usize) -> String {
    let open = code[at..].iter().position(|&b| b == b'{').map(|open| at + open);
    let end = open.map_or(text.len(), |open| group_end(code, open));
    text.get(start..end).unwrap_or_default().to_string()
}

fn rust(text: &str, code: &[u8]) -> Vec<Test> {
    let modules: Vec<_> = words(code)
        .filter(|&at| word(code, at) == "mod")
        .filter_map(|at| {
            let name = skip_space(code, at + "mod".len());
            let open = skip_space(code, name + word(code, name).len());
            (code.get(open) == Some(&b'{')).then(|| (at..group_end(code, open), word(code, name).to_string()))
        })
        .collect();
    let mut tests: Vec<(usize, Test)> = Vec::new();
    let mut at = 0;
    while let Some(found) = code[at..].iter().position(|&b| b == b'#') {
        at += found;
        let Some((found, inner, end)) = attribute(code, at) else {
            at += 1;
            continue;
        };
        let begun = std::mem::replace(&mut at, end);
        if inner || !is_test_function_attribute(&found) {
            continue;
        }
        // Two test attributes can stand above one function.
        if let Some((start, name)) = rust_function(code, end)
            && tests.last().is_none_or(|(last, _)| *last != start)
        {
            let scope = around(&modules, start);
            let text = with_block(text, code, begun, start);
            tests.push((start, Test { scope, name, text }));
        }
    }
    tests.into_iter().map(|(_, test)| test).collect()
}

fn is_test_function_attribute(attribute: &str) -> bool {
    let is_cfg = attribute == "cfg" || attribute.starts_with("cfg(");
    !is_cfg && (is_test_attribute(attribute) || attribute.rsplit("::").next() == Some("quickcheck"))
}

/// Start and name of the function under an attribute that ends at `at`.
fn rust_function(code: &[u8], at: usize) -> Option<(usize, String)> {
    let mut at = skip_space(code, at);
    while let Some((_, _, end)) = attribute(code, at) {
        at = skip_space(code, end);
    }
    loop {
        let found = word(code, at);
        at = skip_space(code, at + found.len());
        match found {
            "fn" => break,
            // `pub(crate)`
            "pub" if code.get(at) == Some(&b'(') => at = skip_space(code, group_end(code, at)),
            "pub" | "const" | "async" | "unsafe" | "extern" => {}
            _ => return None,
        }
    }
    if code[at..].starts_with(b"r#") {
        at += 2;
    }
    let name = word(code, at);
    (!name.is_empty()).then(|| (at, name.to_string()))
}

struct PythonScope {
    indent: usize,
    /// `None` for a function: what it defines is not collected.
    class: Option<PythonClass>,
}

#[derive(Clone)]
struct PythonClass {
    name: String,
    bases: Vec<String>,
}

fn python(text: &str, code: &[u8], is_test_file: bool) -> Vec<Test> {
    let lines = python_lines(code);
    let classes: Vec<PythonClass> = lines.iter().filter_map(|&(_, at)| python_class(code, at)).collect();
    let cases = python_test_cases(&classes);
    let mut tests = Vec::new();
    let mut open: Vec<PythonScope> = Vec::new();
    for (number, &(indent, at)) in lines.iter().enumerate() {
        while open.last().is_some_and(|scope| scope.indent >= indent) {
            open.pop();
        }
        if let Some(class) = python_class(code, at) {
            open.push(PythonScope {
                indent,
                class: Some(class),
            });
        } else if let Some(name) = python_function(code, at) {
            let scope: Option<Vec<&PythonClass>> = open.iter().map(|s| s.class.as_ref()).collect();
            if let Some(scope) = scope {
                let in_case = scope.last().is_some_and(|class| cases.contains(&class.name.as_str()));
                if (in_case && name.starts_with("test")) || (is_test_file && is_python_test_name(name)) {
                    let next = lines[number + 1..].iter().find(|(other, _)| *other <= indent);
                    let whole = text.get(at..next.map_or(text.len(), |(_, next)| *next));
                    tests.push(Test {
                        scope: scope.iter().map(|class| class.name.clone()).collect(),
                        name: name.to_string(),
                        text: whole.unwrap_or_default().to_string(),
                    });
                }
            }
            open.push(PythonScope { indent, class: None });
        }
    }
    tests
}

/// Indentation and start of each line that begins a statement.
fn python_lines(code: &[u8]) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for line in code.split_inclusive(|&b| b == b'\n') {
        let indent = line.iter().take_while(|b| matches!(b, b' ' | b'\t')).count();
        if depth <= 0 && !line.trim_ascii().is_empty() {
            let width = line[..indent].iter().fold(0, |width, b| match b {
                b'\t' => width / 8 * 8 + 8,
                _ => width + 1,
            });
            lines.push((width, start + indent));
        }
        for b in line {
            depth += i32::from(matches!(b, b'(' | b'[' | b'{')) - i32::from(matches!(b, b')' | b']' | b'}'));
        }
        start += line.len();
    }
    lines
}

fn python_function(code: &[u8], at: usize) -> Option<&str> {
    let at = match word(code, at) {
        "async" => skip_space(code, at + "async".len()),
        _ => at,
    };
    (word(code, at) == "def").then(|| word(code, skip_space(code, at + "def".len())))
}

fn python_class(code: &[u8], at: usize) -> Option<PythonClass> {
    if word(code, at) != "class" {
        return None;
    }
    let at = skip_space(code, at + "class".len());
    let name = word(code, at);
    let open = skip_space(code, at + name.len());
    let bases = if code.get(open) == Some(&b'(') {
        String::from_utf8_lossy(&code[open + 1..group_end(code, open).saturating_sub(1).max(open + 1)])
            .split(',')
            .map(|base| base.trim().rsplit('.').next().unwrap_or_default().to_string())
            .collect()
    } else {
        Vec::new()
    };
    Some(PythonClass {
        name: name.to_string(),
        bases,
    })
}

/// Classes that look like a `unittest.TestCase`: a base has `Test` in its name,
/// or is such a class of the same file.
fn python_test_cases(classes: &[PythonClass]) -> Vec<&str> {
    let mut cases: Vec<&str> = Vec::new();
    loop {
        let more = classes.iter().find(|class| {
            !cases.contains(&class.name.as_str())
                && class
                    .bases
                    .iter()
                    .any(|base| base.contains("Test") || cases.contains(&base.as_str()))
        });
        match more {
            Some(class) => cases.push(&class.name),
            None => return cases,
        }
    }
}

/// `test`, `test_a`, `testA`, `test1`, but not `tested`.
fn is_python_test_name(name: &str) -> bool {
    name.strip_prefix("test").is_some_and(|rest| {
        rest.chars()
            .next()
            .is_none_or(|c| c == '_' || c.is_ascii_uppercase() || c.is_ascii_digit())
    })
}

fn go(text: &str, code: &[u8]) -> Vec<Test> {
    let mut tests = Vec::new();
    let mut start = 0;
    for line in code.split_inclusive(|&b| b == b'\n') {
        let func = start;
        start += line.len();
        if word(code, func) != "func" {
            continue;
        }
        let mut at = skip_space(code, func + "func".len());
        let mut scope = Vec::new();
        if code.get(at) == Some(&b'(') {
            // `(s *Suite)`
            let end = group_end(code, at);
            let suite = words(&code[..end]).filter(|&w| w > at).nth(1);
            scope.extend(suite.map(|w| word(code, w).to_string()));
            at = skip_space(code, end);
        }
        let name = word(code, at);
        let is_test = name
            .strip_prefix("Test")
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_lowercase()));
        if is_test && name != "TestMain" && code.get(skip_space(code, at + name.len())) == Some(&b'(') {
            tests.push(Test {
                scope,
                name: name.to_string(),
                text: with_block(text, code, func, at),
            });
        }
    }
    tests
}

const JS_TEST_MODIFIERS: &[&str] = &[
    "concurrent",
    "each",
    "fail",
    "failing",
    "fails",
    "fixme",
    "for",
    "only",
    "runIf",
    "sequential",
    "serial",
    "skip",
    "skipIf",
    "slow",
    "todo",
];
/// They take arguments of their own, and return what takes the title.
const JS_CALLED_MODIFIERS: &[&str] = &["each", "for", "runIf", "skipIf"];

fn javascript(text: &str, file: &Blanked, is_test_file: bool) -> Found {
    let code = &file.code;
    let mut found = Found::default();
    let mut suites = Vec::new();
    for at in words(code) {
        let Some(call) = js_call(file, at) else {
            continue;
        };
        let title = js_title(text, file, call.open);
        if call.is_suite {
            suites.push((call.open..group_end(code, call.open), title.unwrap_or_default()));
        } else if let Some(name) = title {
            let scope = around(&suites, at);
            let whole = text.get(at..group_end(code, call.open)).unwrap_or_default();
            found.tests.push(Test {
                scope,
                name,
                text: whole.to_string(),
            });
        } else {
            found.unnamed += usize::from(is_test_file);
        }
    }
    found
}

struct JsCall {
    is_suite: bool,
    /// The bracket before the title.
    open: usize,
}

/// `it(`, `test.only(`, `describe.each(...)(`, `test<T>(`, at the word `at`.
fn js_call(file: &Blanked, at: usize) -> Option<JsCall> {
    let code = &file.code;
    if at > 0 && code[at - 1] == b'.' {
        return None;
    }
    let first = word(code, at);
    let mut is_suite = match first {
        "test" | "it" => false,
        "describe" | "suite" => true,
        _ => return None,
    };
    let mut end = at + first.len();
    let mut last = "";
    while code.get(end) == Some(&b'.') {
        last = word(code, end + 1);
        // Playwright: `test.describe(`, and hooks such as `test.beforeEach(`.
        is_suite |= last == "describe";
        if last != "describe" && !JS_TEST_MODIFIERS.contains(&last) {
            return None;
        }
        end += 1 + last.len();
    }
    if code.get(end) == Some(&b'<') {
        end += code[end..].iter().position(|&b| matches!(b, b'>' | b'(' | b')'))? + 1;
    }
    if JS_CALLED_MODIFIERS.contains(&last) {
        let table = file.literal_after(end);
        end = match table {
            Some(table) => table.end,
            None => {
                let open = skip_space(code, end);
                (code.get(open) == Some(&b'(')).then(|| group_end(code, open))?
            }
        };
    }
    let open = skip_space(code, end);
    (code.get(open) == Some(&b'(')).then_some(JsCall { is_suite, open })
}

/// The first argument of the call at `open`, when it is one string.
fn js_title(text: &str, file: &Blanked, open: usize) -> Option<String> {
    let title = file.literal_after(open + 1)?;
    let quote = text.as_bytes()[title.start];
    let after = file.code.get(skip_space(&file.code, title.end));
    if !matches!(quote, b'"' | b'\'' | b'`') || !matches!(after, Some(b',' | b')')) {
        return None;
    }
    let mut name = String::new();
    let mut chars = text.get(title.start + 1..title.end - 1)?.chars();
    while let Some(c) = chars.next() {
        name.extend(if c == '\\' { chars.next() } else { Some(c) });
    }
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests;
