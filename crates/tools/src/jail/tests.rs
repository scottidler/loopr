#![allow(clippy::unwrap_used)]

use std::net::TcpListener;

use tempfile::TempDir;

use super::*;

pub(super) const LONG: Duration = Duration::from_secs(60);

pub(super) struct Folders {
    pub(super) dir: TempDir,
    pub(super) packages: Packages,
}

impl Folders {
    /// `None` on a host that cannot make a sandbox.
    pub(super) fn new() -> Option<Self> {
        if !required_by_a_test() {
            return None;
        }
        let dir = TempDir::new().unwrap();
        std::fs::create_dir(dir.path().join("checkout")).unwrap();
        std::fs::write(dir.path().join("checkout/code"), "code\n").unwrap();
        let packages = Packages::new(dir.path().join("packages")).unwrap();
        Some(Self { dir, packages })
    }

    pub(super) fn checkout(&self) -> PathBuf {
        self.dir.path().join("checkout")
    }

    pub(super) fn to_try(&self) -> Jail {
        Jail::to_try(&self.checkout(), &self.packages)
    }

    pub(super) fn to_build(&self) -> Jail {
        Jail::to_build(&self.checkout(), &self.packages)
    }
}

pub(super) async fn ends_with(jail: &Jail, code: i32, script: &str, args: &[&str]) -> String {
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
        folders.dir.path().join("packages/registry/new/new"),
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

#[tokio::test]
async fn a_reviewer_keeps_its_changes_and_the_checkouts_stay() {
    let Some(folders) = Folders::new() else { return };
    let path = |name: &str| folders.dir.path().join(name);
    std::fs::create_dir_all(path("old/.loopr")).unwrap();
    std::fs::write(path("old/code"), "old code\n").unwrap();
    std::fs::write(path("old/.loopr/reviews"), "accepted\n").unwrap();
    let jail_on = |old_is_chosen: bool| {
        let (new, old) = (folders.checkout(), path("old"));
        let (new_changes, old_changes) = (path("new-changes"), path("old-changes"));
        let new = ReviewedCheckout {
            checkout: &new,
            changes: &new_changes,
        };
        let old = ReviewedCheckout {
            checkout: &old,
            changes: &old_changes,
        };
        let (chosen, other) = if old_is_chosen { (old, new) } else { (new, old) };
        Jail::to_review(chosen, Some(other), &path("scratch"), &folders.packages).unwrap()
    };
    let write =
        "cat code ../other/code; ls ../other/.loopr; echo mine > code; echo note > /work/scratch/x; echo x > /tmp/x";
    assert_eq!(ends_with(&jail_on(false), 0, write, &[]).await, "code\nold code\n");
    let read = "cat code ../other/code /work/scratch/x; ls -A /tmp .loopr";
    assert_eq!(
        ends_with(&jail_on(true), 0, read, &[]).await,
        "old code\nmine\nnote\n.loopr:\n\n/tmp:\n"
    );
    assert_eq!(
        std::fs::read_to_string(folders.checkout().join("code")).unwrap(),
        "code\n"
    );

    let host = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = host.local_addr().unwrap().port().to_string();
    ends_with(&jail_on(false), 1, "exec 3<> /dev/tcp/127.0.0.1/$1", &[&port]).await;
}

#[tokio::test]
async fn a_reviewer_sees_both_ends_of_a_long_output() {
    let Some(folders) = Folders::new() else { return };
    let (checkout, changes) = (folders.checkout(), folders.dir.path().join("changes"));
    let chosen = ReviewedCheckout {
        checkout: &checkout,
        changes: &changes,
    };
    let jail = Jail::to_review(chosen, None, &folders.dir.path().join("scratch"), &folders.packages).unwrap();
    let output = ends_with(&jail, 0, "seq 100000", &[]).await;
    assert!(output.starts_with("1\n2\n") && output.ends_with("99999\n100000\n"));
    let marker = "\n[... 572895 bytes are missing here. Print only the part that you need ...]\n";
    assert!(output.contains(marker) && output.len() < 16_200, "{}", output.len());
    let whole = ends_with(&jail, 0, "seq 3000", &[]).await;
    assert_eq!(whole.lines().count(), 3000);
}

// ---------- A session ----------

const NO_SECRET: SecretFile<'_> = SecretFile {
    inside: "/work/secret",
    content: b"",
};

async fn next(session: &mut Session) -> Option<String> {
    let line = tokio::time::timeout(LONG, session.line()).await;
    line.expect("a line in time").unwrap()
}

#[tokio::test]
async fn a_session_goes_on_between_two_questions() {
    let Some(folders) = Folders::new() else { return };
    let mut jail = folders.to_try();
    jail.set("ADDED", "yes");
    jail.in_memory("/work/memory");
    jail.show(&folders.checkout().join("code"), "/work/shown");
    let secret = SecretFile {
        inside: "/work/memory/secret",
        content: b"hidden\n",
    };
    let script = r#"
        cat /work/memory/secret; stat -c %a /work/memory/secret; echo "$1 $ADDED"; cat /work/shown
        while IFS= read -r -d '' question; do
            printf '%s' "$question" >> /work/memory/all; wc -c < /work/memory/all; echo error >&2
        done
    "#;
    let mut session = jail.start(script, &["arg"], secret).unwrap();
    for expected in ["hidden", "600", "arg yes", "code"] {
        assert_eq!(next(&mut session).await.as_deref(), Some(expected));
    }
    // Longer than a pipe, and with the byte that ends a question.
    let long = "x".repeat(200_000) + "\0\n";
    for expected in ["200001", "400002"] {
        tokio::time::timeout(LONG, session.ask(&[&long]))
            .await
            .expect("in time")
            .unwrap();
        assert_eq!(next(&mut session).await.as_deref(), Some(expected));
        assert_eq!(next(&mut session).await.as_deref(), Some("error"));
    }
}

#[tokio::test]
async fn a_line_is_whole_also_when_the_wait_for_it_was_given_up() {
    let Some(folders) = Folders::new() else { return };
    let script = "printf first; read -r -d '' go; echo ' second'; printf end";
    let mut session = folders.to_try().start(script, &[], NO_SECRET).unwrap();
    // The first half has arrived long before the last of these.
    for _ in 0..20 {
        let waited = tokio::time::timeout(Duration::from_millis(50), session.line()).await;
        assert!(waited.is_err(), "{waited:?}");
    }
    session.ask(&["go"]).await.unwrap();
    assert_eq!(next(&mut session).await.as_deref(), Some("first second"));
    assert_eq!(next(&mut session).await.as_deref(), Some("end"));
    assert_eq!(next(&mut session).await, None);
}

#[tokio::test]
async fn a_line_without_an_end_is_an_error() {
    let Some(folders) = Folders::new() else { return };
    let endless = "head -c 20000000 /dev/zero | tr '\\0' x; sleep 60";
    let mut session = folders.to_try().start(endless, &[], NO_SECRET).unwrap();
    let line = tokio::time::timeout(LONG, session.line()).await.expect("in time");
    assert!(line.unwrap_err().to_string().contains("no end"));
}

/// Longer than any pipe, so that nothing may wait for somebody who reads it.
#[tokio::test]
async fn a_secret_of_any_length_gets_there() {
    let Some(folders) = Folders::new() else { return };
    let secret = SecretFile {
        inside: "/work/secret",
        content: &[b'x'; 5_000_000],
    };
    let count = "tr -d x < /work/secret | wc -c; wc -c < /work/secret";
    let mut session = folders.to_try().start(count, &[], secret).unwrap();
    assert_eq!(next(&mut session).await.as_deref(), Some("0"));
    assert_eq!(next(&mut session).await.as_deref(), Some("5000000"));
}
