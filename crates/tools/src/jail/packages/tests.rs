#![allow(clippy::unwrap_used)]

use tempfile::TempDir;

use super::super::tests::{Folders, ends_with};
use super::*;
use crate::env::scrubbed;

fn write(file: &Path, text: &str) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

fn run(folder: &Path, program: &str, args: &[&str], cargo_home: &Path) -> String {
    let mut cmd = scrubbed(std::process::Command::new(program));
    cmd.current_dir(folder).args(args).env("CARGO_HOME", cargo_home);
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A crate in a repository of its own, whose address is only good on the host.
fn library(folder: &Path, name: &str, cargo_home: &Path) -> String {
    let repo = folder.join(name);
    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    write(&repo.join("Cargo.toml"), &manifest);
    write(
        &repo.join("src/lib.rs"),
        "pub const WORDS: &str = \"from the library\";\n",
    );
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--no-gpg-sign",
            "-m",
            "x",
        ],
    ] {
        run(&repo, "git", args, cargo_home);
    }
    format!("file://{}", repo.display())
}

/// A program that depends on the crate `library` at `url`, with everything in the caches.
fn program(folder: &Path, library: &str, url: &str, cargo_home: &Path) {
    let manifest = format!(
        "[package]\nname = \"program\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [dependencies]\n{library} = {{ git = \"{url}\" }}\n[workspace]\n"
    );
    write(&folder.join("Cargo.toml"), &manifest);
    let main = format!("fn main() {{ println!(\"{{}}\", {library}::WORDS); }}\n");
    write(&folder.join("src/main.rs"), &main);
    run(folder, "cargo", &["fetch", "-q"], cargo_home);
}

/// The cache of cargo is a real one. The library is not where its address says, so only
/// the cache can have it.
#[tokio::test]
async fn only_the_repositories_of_the_lock_files_are_in_the_jail_and_they_build_offline() {
    let Some(mut folders) = Folders::new() else { return };
    let host = TempDir::new().unwrap();
    let cargo_home = host.path().join("cargo");
    std::fs::create_dir(&cargo_home).unwrap();
    let used = library(host.path(), "used", &cargo_home);
    let private = library(host.path(), "private", &cargo_home);
    program(&folders.checkout(), "used", &used, &cargo_home);
    program(&host.path().join("another"), "private", &private, &cargo_home);
    let known = std::fs::read_dir(cargo_home.join("git/db")).unwrap().count();
    assert_eq!(known, 2);

    let packages = folders.dir.path().join("lent");
    folders.packages = Packages::over(packages, Some(cargo_home), None).unwrap();
    folders.packages.lend_repositories(&folders.checkout()).unwrap();
    // The second version of the code names the same ones.
    folders.packages.lend_repositories(&folders.checkout()).unwrap();
    let script = "ls $CARGO_HOME/git/db $CARGO_HOME/git/checkouts | grep -o '^[a-z][a-z]*-'\n\
                  cargo run -q 2>&1 && grep -rl 'from the library' $CARGO_HOME/git/checkouts | grep -c private";
    for jail in [folders.to_try(), folders.to_build()] {
        assert_eq!(
            ends_with(&jail, 1, script, &[]).await,
            "used-\nused-\nfrom the library\n0\n"
        );
    }
}

/// The cache of uv is made by hand, with the names that uv 0.13 gives.
#[tokio::test]
async fn what_uv_has_of_other_projects_is_hidden() {
    let Some(mut folders) = Folders::new() else { return };
    let host = TempDir::new().unwrap();
    let uv = host.path().join("uv");
    let public = [
        "wheels-v7/pypi/public",
        "archive-v0/public/code",
        "sdists-v10/pypi/public",
    ];
    for file in public {
        write(&uv.join(file), "public");
    }
    for (name, commit, url) in [
        ("aaaa", "1111111", "https://github.com/me/used"),
        ("bbbb", "2222222", "https://github.com/me/private"),
    ] {
        let fetched = format!("{commit}\t\t'{commit}' of {url}\n");
        write(&uv.join(format!("git-v1/db/{name}/.git/FETCH_HEAD")), &fetched);
        write(&uv.join(format!("git-v1/checkouts/{name}/{commit}/code")), name);
        write(&uv.join(format!("archive-v0/of-{name}/code")), name);
        let build = uv.join(format!("sdists-v10/git/{name}/{commit}"));
        std::fs::create_dir_all(&build).unwrap();
        symlink(format!("../../../../archive-v0/of-{name}"), build.join("wheel")).unwrap();
    }
    for kind in ["path", "editable"] {
        let build = uv.join(format!("sdists-v10/{kind}/cccc/one"));
        write(&uv.join(format!("archive-v0/{kind}/code")), kind);
        std::fs::create_dir_all(&build).unwrap();
        symlink(format!("../../../../archive-v0/{kind}"), build.join("wheel")).unwrap();
    }
    write(&uv.join("environments-v2/tool/code"), "a tool");

    let lock = "source = { git = \"https://github.com/me/used?rev=main#1111111222222233333334444444555555566666\" }\n";
    write(&folders.checkout().join("below/uv.lock"), lock);
    folders.packages = Packages::over(folders.dir.path().join("lent"), None, Some(uv)).unwrap();
    folders.packages.lend_repositories(&folders.checkout()).unwrap();
    let script = "cd $UV_CACHE_DIR; find . -type f -printf '%P\\n' | sort; cat sdists-v10/git/*/*/wheel/code";
    let shown = "archive-v0/of-aaaa/code\narchive-v0/public/code\ngit-v1/checkouts/aaaa/1111111/code\n\
                 git-v1/db/aaaa/.git/FETCH_HEAD\nsdists-v10/pypi/public\nwheels-v7/pypi/public\naaaa";
    for jail in [folders.to_try(), folders.to_build()] {
        assert_eq!(ends_with(&jail, 0, script, &[]).await, shown);
    }
}

#[test]
fn the_same_repository_has_one_address() {
    for url in [
        "https://github.com/Me/one",
        "https://github.com/me/one.git",
        "ssh://git@github.com/me/one/",
        "https://me:token@github.com/me/one",
        "git@github.com:me/one.git",
        "github.com:me/one",
    ] {
        assert_eq!(canonical(url), "github.com/me/one", "{url}");
    }
    assert_ne!(canonical("https://gitlab.com/me/one"), "github.com/me/one");

    let mut locked = Locked::default();
    locked.read(
        "source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
         source = \"git+https://github.com/me/one?tag=v1#abc\"\nsource = \"git+ssh://git@github.com/me/two#def\"\n",
    );
    assert_eq!(Vec::from_iter(&locked.urls), ["github.com/me/one", "github.com/me/two"]);
    assert_eq!(Vec::from_iter(&locked.commits), ["abc", "def"]);
}
