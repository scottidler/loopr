//! Which paths a Work may change. The decomposer checks a scope with this, and
//! `agents` holds a Work to it.

/// Whether a Work with the scope `files` may change `path`. An entry that ends in `/` is
/// a folder with everything in it. Any other entry is that one file. Both sides are
/// relative to the root of the repo, with or without a leading `./`.
pub fn scope_allows(files: &[String], path: &str) -> bool {
    let path = path.strip_prefix("./").unwrap_or(path);
    files.iter().any(|entry| {
        let entry = entry.strip_prefix("./").unwrap_or(entry);
        match entry.strip_suffix('/') {
            // A bare "/" is no folder. It allows nothing rather than everything.
            Some(folder) => !folder.is_empty() && path.starts_with(entry),
            None => path == entry,
        }
    })
}

/// Whether `files` has `path` by its own name, and not only a folder above it.
pub fn scope_names(files: &[String], path: &str) -> bool {
    let bare = |path: &str| path.strip_prefix("./").unwrap_or(path).to_string();
    files.iter().any(|entry| bare(entry) == bare(path))
}

#[cfg(test)]
mod tests {
    use super::{scope_allows, scope_names};

    #[test]
    fn a_folder_does_not_name_what_is_in_it() {
        let files = ["src/".to_string(), "./a.rs".to_string()];
        assert!(scope_names(&files, "a.rs") && scope_names(&files, "./a.rs"));
        assert!(!scope_names(&files, "src/a.rs"));
    }

    #[test]
    fn a_folder_needs_its_slash_and_a_file_its_whole_path() {
        let allows = |entry: &str, path: &str| scope_allows(&[entry.to_string()], path);
        for (entry, path) in [
            ("src/a.rs", "src/a.rs"),
            ("./src/a.rs", "src/a.rs"),
            ("src/", "./src/deep/a.rs"),
        ] {
            assert!(allows(entry, path), "{entry} {path}");
        }
        for (entry, path) in [
            ("src", "src/a.rs"),
            ("a.rs", "src/a.rs"),
            ("src/", "src2/a.rs"),
            ("/", "src/a.rs"),
        ] {
            assert!(!allows(entry, path), "{entry} {path}");
        }
    }
}
