#![allow(clippy::unwrap_used)]

use std::net::TcpListener;

use tempfile::TempDir;

use super::*;
use crate::detect_bwrap_functional;

const LONG: Duration = Duration::from_secs(60);

struct Folders {
    dir: TempDir,
    packages: Packages,
}

impl Folders {
    /// `None` on a host that cannot make a sandbox.
    fn new() -> Option<Self> {
        if !detect_bwrap_functional() {
            eprintln!("skipped: bwrap is not functional on this host");
            return None;
        }
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("checkout")).unwrap();
        std::fs::write(dir.path().join("checkout/code"), "code\n").unwrap();
        let packages = Packages::new(dir.path().join("packages")).unwrap();
        Some(Self { dir, packages })
    }

    fn checkout(&self) -> PathBuf {
        self.dir.path().join("checkout")
    }

    fn to_try(&self) -> Jail {
        Jail::to_try(&self.checkout(), &self.packages)
    }

    fn to_build(&self) -> Jail {
        Jail::to_build(&self.checkout(), &self.packages)
    }
}

async fn ends_with(jail: &Jail, code: i32, script: &str, args: &[&str]) -> String {
    let run = jail.run(script, args, LONG).await.unwrap();
    assert_eq!((run.exit_code, run.timed_out), (code, false), "{}", run.output);
    run.output
}

#[tokio::test]
async fn it_shows_no_home_no_host_folder_and_no_variable_of_the_daemon() {
    let Some(folders) = Folders::new() else { return };
    let script = r#"
        ls -A "$HOME"; ls -A /tmp
        for hidden in "$@" /run/user /home/*/.ssh /home/*/.gitconfig; do
            if [ -e "$hidden" ]; then echo "shown: $hidden"; fi
        done
        env | cut -d= -f1 | grep -E '^(CARGO_MANIFEST_DIR|USER|SSH_AUTH_SOCK)$'
        pwd
    "#;
    let hidden = folders.dir.path().to_str().unwrap();
    let repo = env!("CARGO_MANIFEST_DIR");
    for jail in [folders.to_try(), folders.to_build()] {
        assert_eq!(ends_with(&jail, 0, script, &[hidden, repo]).await, "/work/checkout\n");
    }
}

#[tokio::test]
async fn a_try_leaves_nothing_and_a_build_leaves_its_files() {
    let Some(folders) = Folders::new() else { return };
    let script = "echo x > new; echo x > $CARGO_HOME/registry/new; rm code; echo x > $HOME/x; echo x > /tmp/x";
    let made = [
        folders.checkout().join("new"),
        folders.packages.folder.join("registry/new/new"),
    ];

    ends_with(&folders.to_try(), 0, script, &[]).await;
    assert!(made.iter().all(|path| !path.exists()));
    assert!(folders.checkout().join("code").exists());

    ends_with(&folders.to_build(), 0, script, &[]).await;
    assert!(made.iter().all(|path| path.exists()));
    let user = home_of("CARGO_HOME", ".cargo").unwrap().join("registry/new");
    assert!(!user.exists(), "the cache of the user has changed");
    // What the build got is there for the tries.
    let see = "cat new $CARGO_HOME/registry/new; ls $HOME/x /tmp/x 2> /dev/null; test -e code";
    assert_eq!(ends_with(&folders.to_try(), 1, see, &[]).await, "x\nx\n");
}

#[tokio::test]
async fn only_a_build_reaches_the_network() {
    let Some(folders) = Folders::new() else { return };
    let host = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = host.local_addr().unwrap().port().to_string();
    let connect = "exec 3<> /dev/tcp/127.0.0.1/$1";
    ends_with(&folders.to_build(), 0, connect, &[&port]).await;
    ends_with(&folders.to_try(), 1, connect, &[&port]).await;
}

#[tokio::test]
async fn it_stops_at_its_limit_and_keeps_the_end_of_the_output() {
    let Some(folders) = Folders::new() else { return };
    let limit = Duration::from_millis(500);
    let run = folders.to_try().run("echo before; sleep 60", &[], limit).await.unwrap();
    assert!(run.timed_out);
    assert_eq!((run.exit_code, run.output.as_str()), (124, "before\n"));

    // That exit code alone is no timeout.
    let long = "seq 100000; exit 124";
    let output = ends_with(&folders.to_try(), 124, long, &[]).await;
    assert!(output.ends_with("99999\n100000\n") && output.len() <= 4000, "{output}");
}

#[tokio::test]
async fn a_process_in_the_background_does_not_keep_it_open() {
    let Some(folders) = Folders::new() else { return };
    let begun = Instant::now();
    ends_with(&folders.to_try(), 3, "sleep 40 & exit 3", &[]).await;
    assert!(begun.elapsed() < Duration::from_secs(20));
}
