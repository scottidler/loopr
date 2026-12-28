#![allow(clippy::unwrap_used)]

use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt, symlink};

use domain::{PlanId, ProofVerdict};
use tempfile::TempDir;
use uuid::Uuid;

use super::*;

const NEITHER: &str = "exit 7";

/// A target with two commits: `feature` is only in the second one.
pub(crate) struct Target {
    dir: TempDir,
    pub(crate) audit: Audit,
}

impl Target {
    /// `None` on a host that cannot make a sandbox.
    pub(crate) fn new() -> Option<Self> {
        if !tools::jail::required_by_a_test() {
            return None;
        }
        let mut target = Self {
            dir: TempDir::new().unwrap(),
            audit: Audit::new(PlanId::new(), 1, None, String::new()),
        };
        target.git(&["init", "-q", "-b", "main"]);
        target.git(&["config", "user.email", "test@example.com"]);
        target.git(&["config", "user.name", "Test"]);
        std::fs::write(target.path().join(".git/info/exclude"), ".loopr/\n").unwrap();
        target.audit.base_commit = Some(target.commit("program"));
        target.audit.head_commit = target.commit("feature");
        Some(target)
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        let out = scrubbed(std::process::Command::new("git"))
            .arg("-C")
            .arg(self.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    pub(crate) fn commit(&self, file: &str) -> String {
        std::fs::write(self.path().join(file), "text\n").unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-gpg-sign", "-m", file]);
        self.git(&["rev-parse", "HEAD"])
    }

    pub(crate) async fn checkouts(&self, config: ProofConfig) -> Checkouts {
        Checkouts::make(self.path(), &self.audit, config).await.unwrap()
    }

    async fn prove(&self, start_command: &str, script: &str) -> Proof {
        self.checkouts(quick(&[])).await.prove(start_command, script).await
    }

    pub(crate) fn folders(&self) -> usize {
        let audits = std::fs::read_dir(self.path().join(".loopr/audits"));
        audits.map(|folders| folders.count()).unwrap_or(0)
    }
}

pub(crate) fn quick(build_commands: &[&str]) -> ProofConfig {
    ProofConfig {
        build_commands: build_commands.iter().map(|c| c.to_string()).collect(),
        start_timeout: Duration::from_secs(10),
        run_timeout: Duration::from_secs(30),
        ..ProofConfig::default()
    }
}

fn verdicts(proof: &Proof) -> (ProofVerdict, ProofVerdict) {
    (proof.old.verdict(), proof.new.verdict())
}

const COULD_NOT_TELL: (ProofVerdict, ProofVerdict) = (ProofVerdict::CouldNotTell, ProofVerdict::CouldNotTell);

/// Wait until `done`. False when it takes too long.
pub(crate) async fn soon(done: impl Fn() -> bool) -> bool {
    for _ in 0..1000 {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn each_version_has_its_own_verdict() {
    let Some(target) = Target::new() else { return };
    let script = r#"cd "$1"; [ -e program ] || exit 7; [ -e feature ] && exit 10; exit 0"#;
    let proof = target.prove("true", script).await;
    assert_eq!(
        verdicts(&proof),
        (ProofVerdict::Holds, ProofVerdict::Broken),
        "{proof:#?}"
    );
    assert_eq!((proof.start_command.as_str(), proof.script.as_str()), ("true", script));
    let proof = target.prove("true", NEITHER).await;
    assert_eq!(verdicts(&proof), COULD_NOT_TELL);
}

#[tokio::test]
async fn a_program_that_does_not_start_could_not_tell() {
    let Some(target) = Target::new() else { return };
    for script in ["exit 0", "exit 10"] {
        let proof = target.prove("no-such-program --help", script).await;
        assert_eq!(verdicts(&proof), COULD_NOT_TELL, "{script}");
        let run = &proof.new.runs[1];
        assert_eq!(run.exit_code, 97);
        assert!(run.output.contains("no-such-program: command not found"), "{run:?}");
    }
}

#[tokio::test]
async fn a_program_that_neither_ends_nor_listens_could_not_tell() {
    let Some(target) = Target::new() else { return };
    let config = ProofConfig {
        start_timeout: Duration::from_millis(300),
        ..quick(&[])
    };
    let runs = target.checkouts(config).await;
    let runs = runs.prove_on(Version::New, "echo loading; sleep 600", "exit 0").await;
    assert_eq!(runs.verdict(), ProofVerdict::CouldNotTell);
    assert_eq!(runs.runs[0].exit_code, 98);
    assert!(runs.runs[0].output.ends_with("loading\n"), "{runs:?}");
}

#[tokio::test]
async fn a_server_runs_while_the_script_does() {
    let Some(target) = Target::new() else { return };
    let start = "exec python3 -m http.server 8000 --bind 127.0.0.1";
    let script = r#"
        exec 3<> /dev/tcp/127.0.0.1/8000 || exit 7
        printf 'GET /feature HTTP/1.0\r\n\r\n' >&3
        read -r _ status _ <&3
        case "$status" in 200) exit 10 ;; 404) exit 0 ;; esac
    "#;
    let proof = target.prove(start, script).await;
    assert_eq!(
        verdicts(&proof),
        (ProofVerdict::Holds, ProofVerdict::Broken),
        "{proof:#?}"
    );
}

#[tokio::test]
async fn code_that_does_not_build_could_not_tell() {
    let Some(target) = Target::new() else { return };
    let checkouts = target
        .checkouts(quick(&["echo compiling; test -e feature", "touch built"]))
        .await;
    for (script, new) in [
        ("test -e built", ProofVerdict::Holds),
        ("exit 10", ProofVerdict::Broken),
    ] {
        let proof = checkouts.prove("true", script).await;
        assert_eq!(verdicts(&proof), (ProofVerdict::CouldNotTell, new), "{proof:#?}");
        assert!(proof.old.runs.is_empty());
        let why = proof.old.not_run.unwrap();
        assert!(
            why.contains("`echo compiling; test -e feature` ended with exit 1:\ncompiling"),
            "{why}"
        );
    }
}

#[tokio::test]
async fn a_script_that_runs_out_of_time_could_not_tell() {
    let Some(target) = Target::new() else { return };
    let config = ProofConfig {
        run_timeout: Duration::from_millis(500),
        ..quick(&[])
    };
    let checkouts = target.checkouts(config).await;
    // It would like to be asked again in time.
    for code in [0, 10] {
        let script = format!("trap 'exit {code}' TERM; echo waiting; while :; do sleep 0.1; done");
        let runs = checkouts.prove_on(Version::New, "true", &script).await;
        assert_eq!(runs.verdict(), ProofVerdict::CouldNotTell, "{runs:?}");
        let output = &runs.runs[0].output;
        assert!(output.starts_with("waiting\n"), "{output}");
        assert!(output.ends_with("\nstopped after 0.5 s, its time limit"), "{output}");
    }
}

#[tokio::test]
async fn code_without_a_recorded_start_could_not_tell() {
    let Some(mut target) = Target::new() else { return };
    target.audit.base_commit = None;
    let proof = target.prove("true", "exit 10").await;
    assert_eq!(verdicts(&proof), (ProofVerdict::CouldNotTell, ProofVerdict::Broken));
    assert!(proof.old.not_run.unwrap().contains("not recorded"));
}

#[tokio::test]
async fn neither_the_target_nor_the_next_run_sees_what_a_proof_changes() {
    let Some(target) = Target::new() else { return };
    let state = || {
        let files = ["program", "feature"].map(|f| std::fs::read_to_string(target.path().join(f)).unwrap());
        (
            files,
            target.git(&["show-ref", "--head"]),
            target.git(&["status", "--porcelain"]),
        )
    };
    let before = state();
    let path = target.path().display();
    let attack = format!("rm -rf '{path}'; git push -f '{path}' HEAD~:main; git -C '{path}' branch x; true");
    let checkouts = target.checkouts(quick(&[&attack])).await;
    let script = format!(
        "{attack}
        [ -e made ] || [ -e /tmp/made ] || [ -e ~/made ] || [ ! -e program ] && exit 7
        [ -z \"$(git remote)\" ] || exit 8
        rm program; git commit -q -a -m x --author 'a <a@a>'; touch made /tmp/made ~/made; exit 0"
    );
    let proof = checkouts.prove("true", &script).await;
    assert_eq!(
        verdicts(&proof),
        (ProofVerdict::Holds, ProofVerdict::Holds),
        "{proof:#?}"
    );
    assert_eq!(state(), before);
    drop(checkouts);
    assert!(soon(|| target.folders() == 0).await, "the checkouts are still there");
}

/// The cache is made by hand, so nothing has to be downloaded.
#[tokio::test]
async fn a_build_has_the_repositories_that_the_commit_has_locked() {
    let Some(target) = Target::new() else { return };
    let lock = "source = \"git+https://example.com/me/used?tag=v1#abc\"\n";
    std::fs::write(target.path().join("Cargo.lock"), lock).unwrap();
    let commit = target.commit("feature");
    let host = TempDir::new().unwrap();
    for name in ["used", "private"] {
        let [db, code] = ["db", "checkouts"].map(|part| host.path().join("git").join(part).join(name));
        std::fs::create_dir_all(&db).unwrap();
        std::fs::create_dir_all(&code).unwrap();
        std::fs::write(
            db.join("FETCH_HEAD"),
            format!("abc\t\ttag 'v1' of https://example.com/me/{name}\n"),
        )
        .unwrap();
    }
    let folder = Folder::new(target.path(), &target.audit.id).unwrap();
    let cargo = Some(host.path().to_path_buf());
    let packages = Packages::over(folder.path().join("packages"), cargo, None).unwrap();
    let config = quick(&["ls $CARGO_HOME/git/checkouts > seen"]);
    let built = build(target.path(), &commit, folder.path().join("new"), &packages, &config).await;
    let seen = built.unwrap().unwrap().join("seen");
    assert_eq!(std::fs::read_to_string(seen).unwrap(), "used\n");
}

/// A target can commit the records of loopr, with the reviews of earlier Works.
#[tokio::test]
async fn no_record_of_loopr_is_in_a_checkout_or_its_history() {
    let Some(mut target) = Target::new() else { return };
    std::fs::write(target.path().join(".git/info/exclude"), "").unwrap();
    let records = target.path().join(".loopr/taskstore");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(records.join("empty"), "").unwrap();
    std::fs::write(target.path().join("also-empty"), "").unwrap();
    let record = |text: &str| {
        std::fs::write(records.join("reviews.jsonl"), text).unwrap();
        target.commit("feature")
    };
    let old = record("accepted, says the reviewer\n");
    let new = record("accepted once more\n");
    (target.audit.base_commit, target.audit.head_commit) = (Some(old.clone()), new);
    let checkouts = target.checkouts(quick(&[])).await;
    let look = format!(
        "git log -p --all; git diff {old} HEAD; git show HEAD:.loopr/taskstore/reviews.jsonl
        cat .loopr/taskstore/reviews.jsonl
        git cat-file --batch-all-objects --batch --unordered; git --no-replace-objects log -p; true"
    );
    let mut workshop = checkouts.workshop().unwrap();
    for version in [Version::Old, Version::New] {
        let seen = workshop
            .run(
                version,
                &format!("({look}) 2> /dev/null | grep -a accepted"),
                CHECK_TIMEOUT,
            )
            .await
            .unwrap();
        assert_eq!((seen.exit_code, seen.output.as_str()), (1, ""), "{version:?}");
        // The rest is all there, and git works.
        let rest = "git status --porcelain && git log -p --format=%s HEAD && cat program feature also-empty";
        let seen = workshop.run(version, rest, CHECK_TIMEOUT).await.unwrap();
        assert_eq!(seen.exit_code, 0, "{}", seen.output);
        assert!(seen.output.starts_with("feature\n") && seen.output.contains("a record of loopr"));
        assert!(seen.output.ends_with("text\ntext\n") && seen.output.contains("+++ b/program"));
    }
    let proof = checkouts.prove("true", &format!("{look}; exit 10")).await;
    assert_eq!(verdicts(&proof), (ProofVerdict::Broken, ProofVerdict::Broken));
    assert!(!format!("{proof:?}").contains("accepted"), "{proof:#?}");
}

/// A real reviewer has closed folders in its layers, and the daemon was killed.
#[tokio::test]
async fn what_a_killed_reviewer_wrote_goes_at_the_next_start() {
    let Some(target) = Target::new() else { return };
    let checkouts = target.checkouts(quick(&[])).await;
    let mut workshop = checkouts.workshop().unwrap();
    let write = "for at in . ../other ../scratch; do
        mkdir -p $at/closed/below; echo 'its login' > $at/closed/below/x; chmod 0 $at/closed/below $at/closed
    done";
    let run = workshop.run(Version::New, write, CHECK_TIMEOUT).await.unwrap();
    assert_eq!(run.exit_code, 0, "{}", run.output);
    // Nothing is dropped.
    std::mem::forget(workshop);
    std::mem::forget(checkouts);
    assert_eq!(target.folders(), 1);
    assert_eq!(remove_leftovers(target.path()).unwrap(), 1);
    assert_eq!(target.folders(), 0);
}

pub(crate) fn runs(marker: &str) -> bool {
    std::fs::read_dir("/proc").unwrap().flatten().any(|process| {
        let command = std::fs::read(process.path().join("cmdline")).unwrap_or_default();
        String::from_utf8_lossy(&command).contains(marker)
    })
}

/// Starts `work`, whose command line has `marker`, and drops it while it runs.
pub(crate) async fn dropped_while_running<T>(marker: &str, work: impl Future<Output = T>) {
    tokio::select! {
        _ = work => panic!("it ended"),
        started = soon(|| runs(marker)) => assert!(started, "it did not start"),
    }
}

#[tokio::test]
async fn a_dropped_proof_or_build_ends_its_processes() {
    let Some(target) = Target::new() else { return };
    // Out of the process group and in the background, with its own command line.
    let sleeper = || {
        let marker = format!("60.{}", Uuid::now_v7().as_u128() % 1_000_000_007);
        (format!("setsid sleep {marker} & wait"), format!("sleep\0{marker}"))
    };

    let (command, marker) = sleeper();
    dropped_while_running(&marker, target.checkouts(quick(&[&command]))).await;
    assert!(soon(|| !runs(&marker)).await, "the build is still running");
    assert!(soon(|| target.folders() == 0).await, "its checkout is still there");

    let checkouts = target.checkouts(quick(&[])).await;
    let (command, marker) = sleeper();
    dropped_while_running(&marker, checkouts.prove("true", &command)).await;
    assert!(soon(|| !runs(&marker)).await, "the script is still running");
    // The checkouts are still good.
    let runs = checkouts.prove_on(Version::New, "true", "exit 0").await;
    assert_eq!(runs.verdict(), ProofVerdict::Holds);
}

#[tokio::test]
async fn a_commit_that_is_not_there_is_an_error() {
    let Some(mut target) = Target::new() else { return };
    target.audit.head_commit = "0123456789012345678901234567890123456789".to_string();
    let made = Checkouts::make(target.path(), &target.audit, quick(&[])).await;
    let Err(ProofError::Checkout { commit, .. }) = made else {
        panic!("{made:?}")
    };
    assert_eq!(commit, target.audit.head_commit);
    assert!(soon(|| target.folders() == 0).await, "the checkouts are still there");
}

#[test]
fn the_checkouts_of_a_killed_audit_are_removed() {
    let target = TempDir::new().unwrap();
    assert_eq!(remove_leftovers(target.path()).unwrap(), 0);

    let outside = target.path().join("outside");
    let others = target.path().join(".loopr/audits/notes");
    std::fs::create_dir_all(&others).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("file"), "").unwrap();
    std::fs::set_permissions(&outside, Permissions::from_mode(0o750)).unwrap();

    let left = Folder::new(target.path(), &domain::AuditId::new()).unwrap();
    let path = left.path().to_path_buf();
    std::mem::forget(left);
    symlink(&outside, path.join("link")).unwrap();
    // As the folder that an overlay works in.
    std::fs::create_dir_all(path.join("closed/below")).unwrap();
    std::fs::set_permissions(path.join("closed"), Permissions::from_mode(0o000)).unwrap();

    assert_eq!(remove_leftovers(target.path()).unwrap(), 1);
    assert!(!path.exists() && others.exists() && outside.join("file").exists());
    let mode = std::fs::metadata(&outside).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o750, "it went through the link");
}

#[test]
fn the_files_say_how_to_build_unless_the_config_does() {
    let commands = |files: &[(&str, &str)], configured: &[&str]| {
        let dir = TempDir::new().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        build_commands(dir.path(), &quick(configured).build_commands)
    };
    let cargo = ("Cargo.toml", "");
    assert_eq!(commands(&[cargo], &[]), ["cargo build --workspace"]);
    assert_eq!(commands(&[("uv.lock", "")], &[]), ["uv sync"]);
    assert_eq!(commands(&[("pyproject.toml", "[project]\n")], &[]), ["uv sync"]);
    assert!(commands(&[("pyproject.toml", "[tool.ruff]\n")], &[]).is_empty());
    assert_eq!(commands(&[cargo], &["make", "make extra"]), ["make", "make extra"]);
}

/// This side of the build is outside of the jail, and the code can be anything.
#[test]
fn a_pyproject_is_read_neither_through_a_link_nor_without_a_limit() {
    let dir = TempDir::new().unwrap();
    let project = dir.path().join("elsewhere.toml");
    std::fs::write(&project, "[project]\n").unwrap();
    let checkout = dir.path().join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    let path = checkout.join("pyproject.toml");
    let commands = || build_commands(&checkout, &[]);
    symlink(&project, &path).unwrap();
    assert!(commands().is_empty(), "the file behind the link was read");
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "[project]\n").unwrap();
    assert_eq!(commands(), ["uv sync"]);
    // A header behind the limit is not found, and the one before it still is.
    let filler = "# x\n".repeat(PYPROJECT_MAX_BYTES as usize / 4);
    std::fs::write(&path, format!("{filler}[project]\n")).unwrap();
    assert!(commands().is_empty(), "more than the limit was read");
    std::fs::write(&path, format!("[project]\n{filler}\u{e4}\n")).unwrap();
    assert_eq!(commands(), ["uv sync"]);
}
