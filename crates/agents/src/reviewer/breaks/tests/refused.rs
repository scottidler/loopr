//! One test per reason to refuse an edit.

use super::*;

/// Why `brk` is refused. Nothing may have run or changed.
async fn refusal(repo: &Repo, brk: &Break) -> String {
    let before = repo.git(&["status", "--porcelain"]);
    let green = runner(|_| vec![check(0, GREEN)]);
    let trial = repo.run(&green, brk).await.unwrap();
    assert_eq!(green.runs.load(Ordering::SeqCst), 0, "{:?}", trial.outcome);
    assert_eq!(repo.git(&["status", "--porcelain"]), before);
    match trial.outcome {
        Outcome::Unclear(Unclear::Refused(why)) => why,
        other => panic!("{brk:?}: {other:?}"),
    }
}

fn in_file(file: &str) -> Break {
    Break {
        file: file.to_string(),
        ..a_break()
    }
}

fn edit_of(old: &str, new: &str) -> Break {
    Break {
        old: old.to_string(),
        new: new.to_string(),
        ..a_break()
    }
}

#[tokio::test]
async fn a_path_that_leaves_the_repo() {
    let repo = Repo::new();
    let absolute = repo.path().join("src/walk.rs");
    for file in [
        absolute.to_str().unwrap(),
        "../walk.rs",
        "src/../src/walk.rs",
        "./src/walk.rs",
        "src/walk.rs/",
        "",
    ] {
        assert!(
            refusal(&repo, &in_file(file)).await.contains("not a plain path"),
            "{file}"
        );
    }
}

#[tokio::test]
async fn a_file_of_loopr() {
    let mut repo = Repo::new();
    repo.write(".loopr/walk.rs", WALK);
    repo.commit();
    assert!(
        refusal(&repo, &in_file(".loopr/walk.rs"))
            .await
            .contains("belongs to loopr")
    );
}

#[tokio::test]
async fn a_test_file() {
    let mut repo = Repo::new();
    let files = [
        "tests/walk.rs",
        "crates/x/tests/common/setup.rs",
        "src/walk/tests.rs",
        "test_walk.py",
        "conftest.py",
        "pkg/walk_test.go",
        "web/walk.test.ts",
        "web/walk.spec.js",
        "web/__tests__/walk.js",
    ];
    for file in files {
        repo.write(file, WALK);
    }
    repo.write("src/latest.rs", WALK);
    repo.commit();
    for file in files {
        assert!(
            refusal(&repo, &in_file(file)).await.contains("is a test file"),
            "{file}"
        );
    }
    let green = runner(|_| vec![check(0, GREEN)]);
    let trial = repo.run(&green, &in_file("src/latest.rs")).await.unwrap();
    assert_eq!(trial.outcome, Outcome::Weak);
}

/// The checks can rewrite a tracked lock file, and that would block the Work
/// for the edit of the reviewer.
#[tokio::test]
async fn a_manifest_or_lock_file() {
    let mut repo = Repo::new();
    let files = [
        "Cargo.toml",
        "crates/x/Cargo.lock",
        "package.json",
        "web/package-lock.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "pyproject.toml",
        "uv.lock",
        "poetry.lock",
        "go.mod",
        "go.sum",
    ];
    for file in files {
        repo.write(file, WALK);
    }
    repo.commit();
    for file in files {
        let why = refusal(&repo, &in_file(file)).await;
        assert!(why.contains("a break in the source code instead"), "{file}: {why}");
    }
    let trial = repo.run(&runner(|_| Vec::new()), &in_file("Cargo.toml")).await.unwrap();
    let Outcome::Unclear(why) = trial.outcome else {
        panic!("{:?}", trial.outcome);
    };
    assert!(why.is_about_the_break());
}

#[tokio::test]
async fn an_untracked_file() {
    let repo = Repo::new();
    repo.write("src/new.rs", WALK);
    for file in ["src/new.rs", "src/missing.rs"] {
        assert!(
            refusal(&repo, &in_file(file)).await.contains("not a tracked file"),
            "{file}"
        );
    }
}

#[tokio::test]
async fn a_tracked_symlink_or_folder() {
    let mut repo = Repo::new();
    symlink("src/walk.rs", repo.path().join("link.rs")).unwrap();
    repo.commit();
    for file in ["link.rs", "src"] {
        assert!(
            refusal(&repo, &in_file(file)).await.ends_with("not a regular file"),
            "{file}"
        );
    }
}

#[tokio::test]
async fn a_file_outside_through_a_symlink() {
    let mut repo = Repo::new();
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("walk.rs"), WALK).unwrap();
    symlink(outside.path(), repo.path().join("vendor")).unwrap();
    repo.commit();
    let why = refusal(&repo, &in_file("vendor/walk.rs")).await;
    assert!(why.contains("not a tracked file"), "{why}");

    // Regular in the commit, a symlink by now.
    std::fs::rename(repo.path().join("src"), repo.path().join("old")).unwrap();
    symlink(outside.path(), repo.path().join("src")).unwrap();
    let why = refusal(&repo, &a_break()).await;
    assert!(why.contains("not a regular file in the checkout"), "{why}");
    assert_eq!(std::fs::read_to_string(outside.path().join("walk.rs")).unwrap(), WALK);
}

#[tokio::test]
async fn a_file_that_is_not_text() {
    let mut repo = Repo::new();
    repo.write("logo.bin", [0xff, 0xfe, 0x00]);
    repo.commit();
    assert!(refusal(&repo, &in_file("logo.bin")).await.contains("not UTF-8"));
}

#[tokio::test]
async fn an_old_text_that_is_not_there_or_empty() {
    let repo = Repo::new();
    assert!(
        refusal(&repo, &edit_of("no such line", "x"))
            .await
            .contains("is not in")
    );
    assert!(refusal(&repo, &edit_of("", "x")).await.contains("is empty"));
}

#[tokio::test]
async fn an_old_text_that_stands_there_twice() {
    let mut repo = Repo::new();
    assert!(
        refusal(&repo, &edit_of("let _ = 1;", ""))
            .await
            .contains("more than once")
    );
    repo.write("src/walk.rs", "const A: &str = \"ababa\";\n");
    repo.commit();
    // The two overlap.
    assert!(refusal(&repo, &edit_of("aba", "x")).await.contains("more than once"));
}

#[tokio::test]
async fn an_edit_of_the_tests_in_a_source_file() {
    let repo = Repo::new();
    for old in ["assert!(!super::walk(\".git\"));", "}\n\n#[cfg(test)]"] {
        assert!(refusal(&repo, &edit_of(old, "")).await.contains("cfg(test)"), "{old}");
    }
}

#[tokio::test]
async fn an_edit_of_comments_or_white_space() {
    let repo = Repo::new();
    for (old, new) in [
        ("/// Skips hidden files.", "/// Skips nothing."),
        (OLD, "        // the behaviour is gone\n        return  false;"),
        (OLD, OLD),
    ] {
        assert!(
            refusal(&repo, &edit_of(old, new)).await.contains("changes no code"),
            "{new}"
        );
    }
}
