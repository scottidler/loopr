use tempfile::TempDir;

use super::*;

fn git(target: &Path, args: &[&str]) {
    let mut git = scrubbed(Command::new("git"));
    let status = git.arg("-C").arg(target).args(args).status().unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repo with the folder name `folder`.
fn repo(dir: &TempDir, folder: &str) -> PathBuf {
    let target = dir.path().join(folder);
    std::fs::create_dir(&target).unwrap();
    git(&target, &["init", "-q"]);
    target
}

fn written(dir: &TempDir, text: &str) -> PathBuf {
    let path = dir.path().join("doc.md");
    std::fs::write(&path, text).unwrap();
    path
}

fn doc(repo: &str) -> String {
    format!(
        "# A shop\n\n### Operator step 1: buy paper (before Phase 1)\n- 80 mm\n\n### Phase 1: Cart\n**Model:** opus\n\
         {repo}\n- Keep it\n- **Success criteria:** it is kept\n\n### Phase 2: Till\n- Add up\n\
         - **Success criteria:** it adds up\n\n### Operator step 2: sell something\n- One thing\n"
    )
}

#[test]
fn the_name_of_a_repo_comes_from_its_address() {
    for (url, name) in [
        ("git@github.com:acme/shop.git", Some("acme/shop")),
        ("https://github.com/acme/shop", Some("acme/shop")),
        ("https://token@github.com/acme/shop.git/", Some("acme/shop")),
        ("ssh://git@github.com:22/acme/shop.git", Some("acme/shop")),
        // No organization, only a folder.
        ("/tmp/build/shop", Some("shop")),
        ("file:///tmp/build/shop.git", Some("shop")),
        ("../shop", Some("shop")),
        ("", None),
    ] {
        assert_eq!(name_in_url(url).as_deref(), name, "{url}");
    }
}

#[test]
fn the_remote_counts_before_the_folder() {
    let dir = TempDir::new().unwrap();
    let target = repo(&dir, "clone-7");
    let path = written(&dir, &doc(""));
    assert_eq!(read(&path, &target, None).unwrap().params.repo, "clone-7");
    git(&target, &["remote", "add", "origin", "git@github.com:acme/shop.git"]);
    assert_eq!(read(&path, &target, None).unwrap().params.repo, "acme/shop");
    assert_eq!(read(&path, &target, Some("a/b")).unwrap().params.repo, "a/b");
}

#[test]
fn a_phase_for_another_repo_says_where_the_name_is_from_and_how_to_set_it() {
    let dir = TempDir::new().unwrap();
    let target = repo(&dir, "clone-7");
    let path = written(&dir, &doc("**Repo:** acme/shop"));
    let error = read(&path, &target, None).unwrap_err().to_string();
    assert!(
        error.contains("is for the repo acme/shop, and this Plan is for clone-7."),
        "{error}"
    );
    let hint = "The name of this repo, \"clone-7\", is the name of its folder, because it has no remote `origin` with \
                a name. `--repo <name>` sets another one.";
    assert!(error.ends_with(hint), "{error}");
    let named = read(&path, &target, Some("acme/shop")).unwrap();
    assert_eq!(named.source.repo, "acme/shop");
    let error = read(&path, &target, Some("acme/bar")).unwrap_err().to_string();
    assert!(error.contains("\"acme/bar\", comes from `--repo`."), "{error}");
}

#[test]
fn another_refusal_says_nothing_about_the_name() {
    let dir = TempDir::new().unwrap();
    let path = written(&dir, "# Notes\n");
    let error = read(&path, &repo(&dir, "shop"), None).unwrap_err().to_string();
    assert!(
        error.starts_with(&format!("{}: loopr cannot build this planning doc:", path.display())),
        "{error}"
    );
    assert!(error.contains("The doc has no phase to build."), "{error}");
    assert!(!error.contains("--repo"), "{error}");
}

#[test]
fn a_doc_that_is_not_there_or_too_long_is_refused() {
    let dir = TempDir::new().unwrap();
    let target = repo(&dir, "shop");
    let error = read(&dir.path().join("no.md"), &target, None).unwrap_err().to_string();
    assert!(error.contains("no.md: the doc cannot be read: "), "{error}");
    let long = format!("{}\n{}", doc(""), "- more\n".repeat(ipc::MAX_DOC_BYTES / 7));
    let error = read(&written(&dir, &long), &target, None).unwrap_err().to_string();
    assert!(error.contains("at most 262144 are possible"), "{error}");
}

/// Before a daemon starts.
#[test]
fn a_short_doc_with_a_too_big_record_is_refused() {
    let dir = TempDir::new().unwrap();
    let references = format!("\n## References\n\n{}:\n\n{}", "l".repeat(1_100), "- a\n".repeat(1_000));
    let path = written(&dir, &format!("{}\n{references}", doc("")));
    let error = read(&path, &repo(&dir, "shop"), None).unwrap_err().to_string();
    assert!(error.contains("the doc is too big: its record can grow to "), "{error}");
}

#[test]
fn the_overview_names_the_steps_and_every_phase() {
    let dir = TempDir::new().unwrap();
    let read = read(&written(&dir, &doc("")), &repo(&dir, "shop"), None).unwrap();
    assert_eq!(
        overview(&read.source),
        "These steps are for you, and come before the first phase. loopr does not wait for them:\n\
         - Operator step 1: buy paper (before Phase 1)\n\
         2 phases of \"A shop\" will be built, one after the other:\n\
         - Phase 1: Cart (Model: opus, only shown)\n\
         - Phase 2: Till\n\
         These steps are for you, after the last phase:\n\
         - Operator step 2: sell something\n"
    );
}

#[test]
fn a_path_begins_where_the_command_does() {
    let (path, cwd) = (Path::new("docs/a.md"), Path::new("/home/me"));
    assert_eq!(resolve(path, None, cwd), Path::new("/home/me/docs/a.md"));
    assert_eq!(
        resolve(path, Some(Path::new("shop")), cwd),
        Path::new("/home/me/shop/docs/a.md")
    );
    assert_eq!(
        resolve(Path::new("/a.md"), Some(Path::new("shop")), cwd),
        Path::new("/a.md")
    );
}
