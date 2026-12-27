use std::os::unix::fs::symlink;
use std::process::Command as StdCommand;

use super::*;
use domain::WorkId;
use tempfile::TempDir;

fn commit(repo: &Path, files: &[(&str, &str)]) -> String {
    for (name, text) in files {
        std::fs::create_dir_all(repo.join(name).parent().unwrap()).unwrap();
        std::fs::write(repo.join(name), text).unwrap();
    }
    let run = |args: &[&str]| {
        let out = scrubbed(StdCommand::new("git")).arg("-C").arg(repo).args(args).output();
        let out = out.unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    run(&["init", "-q"]);
    run(&["add", "-A"]);
    let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    run(&[&who[..], &["commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "x"]].concat());
    run(&["rev-parse", "HEAD"])
}

fn bundle(base: Option<&str>, head: Option<&str>, paths: &[&str]) -> Bundle {
    let mut bundle = Bundle::new(WorkId::new(), "b".to_string(), Vec::new());
    bundle.base_commit = base.map(str::to_string);
    bundle.head_commit = head.map(str::to_string);
    bundle.paths = paths.iter().map(ToString::to_string).collect();
    bundle
}

#[tokio::test]
async fn only_a_config_file_that_the_bundle_broke_is_named() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path();
    let base = commit(
        repo,
        &[
            ("was-fine.json", "{}"),
            ("was-broken.json", "{"),
            ("gone.toml", ""),
            ("fine.yml", "a: 1\n"),
        ],
    );
    std::fs::remove_file(repo.join("gone.toml")).unwrap();
    symlink("elsewhere", repo.join("link.json")).unwrap();
    let long = "[".repeat(MAX_BYTES + 1);
    let middle = commit(repo, &[("was-fine.json", "{\"a\"\n:}"), ("long.json", &long)]);
    let head = commit(
        repo,
        &[
            ("new/a.toml", "a = \"\n"),
            ("was-broken.json", "{{"),
            ("fine.yml", "a: 2\n"),
            ("a.rs", "{"),
        ],
    );
    let all = [
        "was-fine.json",
        "was-broken.json",
        "gone.toml",
        "fine.yml",
        "link.json",
        "long.json",
        "new/a.toml",
        "a.rs",
    ];
    let section = broken_configs(repo, &bundle(Some(&base), Some(&head), &all)).await;
    let lines: Vec<&str> = section.lines().filter(|line| line.contains("this file")).collect();
    assert_eq!(lines.len(), 2, "{section}");
    assert!(
        lines[0].starts_with("was-fine.json: this file does not parse as JSON"),
        "{section}"
    );
    assert!(
        lines[1].starts_with("new/a.toml: this file does not parse as TOML"),
        "{section}"
    );

    // Without a recorded base it is the parent of the head.
    let section = broken_configs(repo, &bundle(None, Some(&head), &all)).await;
    assert!(
        !section.contains("was-fine.json") && section.contains("new/a.toml"),
        "{section}"
    );
    assert_eq!(
        broken_configs(repo, &bundle(Some(&base), Some(&middle), &["fine.yml"])).await,
        ""
    );
    assert_eq!(broken_configs(repo, &bundle(None, None, &all)).await, "");
    assert_eq!(broken_configs(repo, &bundle(Some(&base), Some("nope"), &all)).await, "");
}
