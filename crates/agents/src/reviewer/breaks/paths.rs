//! What the path of a file says about it.

use std::path::Path;

const TEST_DIRS: &[&str] = &["test", "tests", "__tests__"];

/// Checks can rewrite them, and an edit there breaks the build and no behaviour.
const MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "package.json",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "pyproject.toml",
    "uv.lock",
    "poetry.lock",
    "go.mod",
    "go.sum",
];

/// Text, data and images.
const OTHER_EXTENSIONS: &[&str] = &[
    "adoc", "bmp", "cfg", "csv", "gif", "html", "ico", "ini", "jpeg", "jpg", "json", "jsonl", "lock", "md", "png",
    "rst", "snap", "svg", "toml", "tsv", "txt", "webp", "xml", "yaml", "yml",
];

fn name_of(file: &str) -> &str {
    file.rsplit_once('/').map_or(file, |(_, name)| name)
}

pub(super) fn is_test_file(file: &str) -> bool {
    let name = name_of(file);
    let dirs = &file[..file.len() - name.len()];
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    dirs.split('/').any(|dir| TEST_DIRS.contains(&dir))
        || name.starts_with("test_")
        || matches!(name, "tests.rs" | "tests.py" | "conftest.py")
        || stem.ends_with("_test")
        || name.contains(".test.")
        || name.contains(".spec.")
}

/// Of a package, or the lock file of one.
pub(super) fn is_manifest(file: &str) -> bool {
    MANIFESTS.contains(&name_of(file))
}

/// Neither text nor data. A test file can be code.
pub(super) fn is_code(file: &str) -> bool {
    let name = name_of(file);
    let extension = Path::new(name).extension().and_then(|e| e.to_str());
    let is_document = file.starts_with("docs/")
        || ["README", "CHANGELOG", "LICENSE"]
            .iter()
            .any(|stem| name.starts_with(stem));
    !is_document
        && !is_manifest(file)
        && match extension {
            Some(extension) => !OTHER_EXTENSIONS.contains(&extension),
            None => !name.starts_with('.'),
        }
}
