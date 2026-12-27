#![allow(clippy::unwrap_used)]

use std::ffi::OsStr;
use std::os::unix::fs::symlink;

use tempfile::TempDir;

use super::*;

fn file(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "").unwrap();
}

#[test]
fn a_program_is_a_path_or_a_name_in_the_search_path() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    file(&root.join("bin/codex"));
    std::fs::create_dir_all(root.join("first/codex")).unwrap();
    let search = std::env::join_paths([root.join("none"), root.join("first"), root.join("bin")]).unwrap();
    let expected = Program {
        host: root.join("bin/codex"),
        inside: PROGRAM,
    };
    assert_eq!(find(Path::new("codex"), &search).as_ref(), Ok(&expected));
    assert_eq!(find(&root.join("bin/codex"), OsStr::new("")), Ok(expected));
    for missing in [
        PathBuf::from("codex-9"),
        root.join("bin/codex-9"),
        root.join("first/codex"),
    ] {
        let why = find(&missing, &search).unwrap_err();
        assert!(
            why.contains("not installed") && why.contains(missing.to_str().unwrap()),
            "{why}"
        );
    }
}

/// `npm install -g` puts a link to a script on the search path.
#[test]
fn the_package_of_npm_leads_to_the_real_program() {
    for scope in ["codex/node_modules/@openai/codex-linux-x64", "codex-linux-x64"] {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let modules = root.join("lib/node_modules/@openai");
        file(&modules.join("codex/bin/codex.js"));
        std::fs::create_dir(root.join("bin")).unwrap();
        symlink(modules.join("codex/bin/codex.js"), root.join("bin/codex")).unwrap();
        let why = find(&root.join("bin/codex"), OsStr::new("")).unwrap_err();
        assert!(why.contains("was not found in the package"), "{why}");

        let native = modules.join(scope).join("vendor/x86_64-unknown-linux-musl");
        file(&native.join("bin/codex"));
        let found = find(&root.join("bin/codex"), OsStr::new("")).unwrap();
        assert_eq!((found.host, found.inside), (native, "/work/codex"));
    }
}

#[test]
fn the_jail_gets_the_model_of_the_user_and_nothing_that_reaches_out() {
    let home = TempDir::new().unwrap();
    let read = || settings(home.path()).map(|text| text.parse::<Table>().unwrap());
    let bare = read().unwrap();
    assert_eq!(bare.keys().collect::<Vec<_>>(), ["features", "web_search"]);

    let user = "model = \"gpt-x\"\nmodel_reasoning_effort = \"xhigh\"\npersonality = \"pragmatic\"\n\
                notify = [\"run-me\"]\n[mcp_servers.x]\ncommand = \"run-me\"\n[features]\napps = true\n";
    std::fs::write(home.path().join("config.toml"), user).unwrap();
    let kept = read().unwrap();
    assert_eq!(
        (kept["model"].as_str(), kept["model_reasoning_effort"].as_str()),
        (Some("gpt-x"), Some("xhigh"))
    );
    assert_eq!(kept.len(), 5, "{kept}");
    assert_eq!(kept["web_search"].as_str(), Some("disabled"));
    let features = kept["features"].as_table().unwrap();
    for feature in ["apps", "plugins", "hooks", "memories", "browser_use"] {
        assert_eq!(features[feature].as_bool(), Some(false), "{feature}");
    }

    std::fs::write(home.path().join("config.toml"), "model = \"gpt").unwrap();
    assert!(settings(home.path()).unwrap_err().contains("cannot be read"));
}
