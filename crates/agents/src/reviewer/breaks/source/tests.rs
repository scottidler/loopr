#![allow(clippy::unwrap_used)]

use super::{Language, in_rust_test_code, same_code};

/// Each pair is `same`, or each is not.
fn all(file: &str, same: bool, pairs: &[(&str, &str)]) {
    for (a, b) in pairs {
        for (a, b) in [(a, b), (b, a)] {
            assert_eq!(same_code(Language::of(file), a, b), same, "{file}: {a:?} and {b:?}");
        }
    }
}

#[test]
fn rust_comments_and_white_space_are_no_code() {
    all(
        "a.rs",
        true,
        &[
            ("let a = 1; // one", "let a = 1; // two"),
            ("let a = 1;", "/* x /* nested */ y */ let a\n    = 1 ;"),
            ("/// Doc.\nfn a() {}", "fn a() {}"),
            ("f::<'a>('\\''); // '", "f::<'a>('\\''); // x"),
            ("let a = r#\"\"#; // x", "let a = r#\"\"#;"),
            ("let q = b'\"'; // x", "let q = b'\"'; // y"),
            ("let q = 'é'; // x", "let q = 'é'; // y"),
        ],
    );
    all(
        "a.rs",
        false,
        &[
            ("let a = 1;", "let a = 2;"),
            ("let a = \"// x\";", "let a = \"// y\";"),
            ("let a = \"a b\";", "let a = \"a  b\";"),
            ("let a = r#\"x\" // \"#;", "let a = r#\"x\" /// \"#;"),
            ("let a = br\"\\\"; b(); // x", "let a = br\"\\\"; c(); // x"),
            ("return a;", "returna;"),
            ("fn a<'b>() { c('d') }", "fn a<'b>() { c('e') }"),
            ("a();", "// a();"),
        ],
    );
}

#[test]
fn python_comments_and_docstrings_are_no_code_but_indentation_is() {
    all(
        "a.py",
        true,
        &[
            ("a = 1  # one\n", "a = 1\n"),
            ("def f():\n    return 1\n", "def f():\n\n  # why\n  return  1\n"),
            (
                "def f():\n    \"\"\"Old # doc.\"\"\"\n    return 1\n",
                "def f():\n    r'''New\n    doc.'''\n    return 1\n",
            ),
            ("f(a,\n  b)\n", "f(a,   # x\n      b)\n"),
            ("a = 1 + \\\n  2\n", "a = 1 + 2\n"),
        ],
    );
    all(
        "a.py",
        false,
        &[
            ("if a:\n    b()\n    c()\n", "if a:\n    b()\nc()\n"),
            ("a = '# x'\n", "a = '# y'\n"),
            ("a = \"\"\"x\"\"\"\n", "a = \"\"\"y\"\"\"\n"),
            ("a = 'it\\'s' # x\nb()\n", "a = 'it\\'s' # x\nc()\n"),
            (
                "def f():\n    return 1\n",
                "def f():\n    \"\"\"return 1\"\"\"\n    pass\n",
            ),
            ("a()\n", "# a()\n"),
        ],
    );
}

#[test]
fn go_comments_and_white_space_are_no_code() {
    all(
        "a.go",
        true,
        &[
            ("a := 1 // one\n", "a :=  1 /* two */\n"),
            ("s := `//` // x\n", "s := `//`\n"),
            ("r := '\\'' // x\n", "r := '\\''\n"),
        ],
    );
    all(
        "a.go",
        false,
        &[
            ("s := `// x`", "s := `// y`"),
            ("s := \"// x\"", "s := \"// y\""),
            ("s := `\\`; a() // `", "s := `\\`; b() // `"),
            ("a()", "// a()"),
        ],
    );
}

#[test]
fn javascript_and_typescript_comments_and_white_space_are_no_code() {
    for file in ["a.js", "a.tsx", "a.mjs"] {
        all(
            file,
            true,
            &[
                ("const a = 1; // one\n", "const a = 1;\n"),
                ("a /* x */ / b // y\n", "a / b\n"),
                ("x = /['\"/*]/; // a\n", "x = /['\"/*]/;\n"),
                ("t = `a ${b(`}`)} // c`; // d\n", "t = `a ${b(`}`)} // c`;\n"),
                ("<p>don't</p>\n// a\nb", "<p>don't</p>\nb"),
            ],
        );
        all(
            file,
            false,
            &[
                ("t = `// a`", "t = `// b`"),
                ("t = `${`x`} // a`", "t = `${`x`} // b`"),
                ("r = s.replace(/\\/\\/ a/, 'x')", "r = s.replace(/\\/\\/ b/, 'x')"),
                ("return /[/]/ .test(a)", "return /[/]/ .test(b)"),
                ("u = 'http://a'", "u = 'http://b'"),
                ("a()", "// a()"),
            ],
        );
    }
}

#[test]
fn other_files_know_whole_line_comments_only() {
    all(
        "ci.yml",
        true,
        &[("a: 1\n# x\nb: 2\n", "a: 1  \n\nb: 2\n"), ("a {}\n// x\n", "a {}\n")],
    );
    all("ci.yml", false, &[("a: 1\n", "a: 2\n"), ("a:\n  b: 1\n", "a:\nb: 1\n")]);
}

/// Text that ends inside of anything must neither panic nor hang.
#[test]
fn broken_source_is_read_to_its_end() {
    let text =
        "fn é() { /* a */ \"b\\\" r#\"c\"# 'd' `e ${f} \\` '\\'' /g[/]\\// #[cfg(not(test))] #![x] \"\"\"h\"\"\" }";
    let cuts: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
    for (n, &from) in cuts.iter().enumerate() {
        for &to in &cuts[n..] {
            let part = &text[from..to];
            for file in ["a.rs", "a.py", "a.go", "a.js", "a.txt"] {
                assert!(same_code(Language::of(file), part, part));
            }
            in_rust_test_code(part, part.len()..part.len() + 1);
        }
    }
}

/// Whether the one `HERE` in `text` is test code.
fn is_test_code(text: &str) -> bool {
    let at = text.find("HERE").unwrap();
    in_rust_test_code(text, at..at + 4)
}

#[test]
fn code_under_a_test_attribute_is_test_code() {
    for text in [
        "#[cfg(test)]\nmod tests { fn a() { HERE } }",
        "#[cfg(test)]\n#[allow(x)]\npub(crate) mod tests { fn a() { \"}\"; '}'; /* } */ HERE } }",
        "#[cfg(all(test, unix))] fn a() { HERE }",
        "#[cfg(all(test, not(unix)))] fn a() { HERE }",
        "#[test]\nfn a() { HERE }",
        "#[tokio::test(flavor = \"multi_thread\")]\nasync fn a() { HERE }",
        "#[cfg(test)] use a::HERE;",
        "#[cfg(test)] fn a<A, B>(b: B) { HERE }",
        "struct A { #[cfg(test)] a: [u8; HERE], b: u8 }",
        "#![cfg(test)]\nfn a() {}\nfn b() { HERE }",
    ] {
        assert!(is_test_code(text), "{text}");
    }
}

#[test]
fn code_beside_a_test_attribute_is_not_test_code() {
    for text in [
        "fn a() { HERE }\n#[cfg(test)]\nmod tests {}",
        "#[cfg(test)]\nmod tests { fn a() {} }\nfn b() { HERE }",
        "#[cfg(test)]\nmod tests;\nfn b() { HERE }",
        "#[cfg(test)] use a::b;\nfn b() { HERE }",
        "#[cfg(not(test))] fn a() { HERE }",
        "#[cfg(feature = \"test\")] fn a() { HERE }",
        "#[derive(Debug)] struct A { HERE }",
        "// #[cfg(test)]\nfn a() { HERE }",
        "struct A { #[cfg(test)] a: u8, b: HERE }",
    ] {
        assert!(!is_test_code(text), "{text}");
    }
}
