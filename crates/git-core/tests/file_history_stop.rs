#![cfg(unix)]

use l1_git_core::{Coordinator, Limits, Request, Response, run};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const PATIENCE: Duration = Duration::from_secs(10);

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .arg("-C")
        .arg(path)
        .args(["-c", "user.name=Ada", "-c", "user.email=ada@example.test"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .output()
        .unwrap()
        .status
        .success()
}

fn wait_for(what: &str, ready: impl Fn() -> bool) {
    let started = Instant::now();
    while !ready() {
        assert!(started.elapsed() < PATIENCE, "{what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn cancelling_a_file_history_stops_only_the_read_it_names() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "--quiet", "--initial-branch=main"]);
    fs::write(root.join("notes.txt"), "one\n").unwrap();
    git(&root, &["add", "notes.txt"]);
    git(&root, &["commit", "--quiet", "-m", "first"]);
    let oid = git(&root, &["rev-parse", "HEAD"]);

    let real = String::from_utf8(Command::new("which").arg("git").output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_owned();
    let pids = directory.path().join("pids");
    fs::write(&pids, "").unwrap();
    let bin = directory.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(
        bin.join("git"),
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = --follow ]; then echo $$ >> '{}'; exec sleep 60; fi\ndone\nexec '{real}' \"$@\"\n",
            pids.display()
        ),
    )
    .unwrap();
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    // SAFETY: this binary runs one test, and no other thread exists yet.
    unsafe { std::env::set_var("PATH", path) };

    let core = Arc::new(Coordinator::new(
        Limits::default(),
        directory.path().join("undo"),
    ));
    let started = || {
        let pids = fs::read_to_string(&pids).unwrap();
        pids.lines().map(str::to_owned).collect::<Vec<_>>()
    };
    let start = |read: &str| {
        let (sent, answer) = mpsc::channel();
        let core = Arc::clone(&core);
        let request = Request::FileHistory {
            path: root.to_str().unwrap().to_owned(),
            oid: oid.clone(),
            file: "notes.txt".to_owned(),
            read: read.to_owned(),
        };
        thread::spawn(move || sent.send(run(&core, request)).unwrap());
        answer
    };
    let cancel = |read: &str| {
        let request = Request::CancelFileHistory {
            read: read.to_owned(),
        };
        assert!(matches!(
            run(&core, request),
            Ok(Response::CancelFileHistory)
        ));
    };

    cancel("never started");
    let left = start("left");
    wait_for("the first read never started", || started().len() == 1);
    let opened_again = start("opened again");
    wait_for("the second read never started", || started().len() == 2);
    let pids = started();

    cancel("never started");
    cancel("left");
    assert!(
        left.recv_timeout(PATIENCE)
            .expect("the cancelled read never returned")
            .is_err()
    );
    wait_for("the cancelled Git is still running", || !alive(&pids[0]));
    assert!(
        opened_again
            .recv_timeout(Duration::from_millis(500))
            .is_err(),
        "the same file's other read goes on"
    );
    assert!(alive(&pids[1]));

    cancel("opened again");
    assert!(opened_again.recv_timeout(PATIENCE).unwrap().is_err());
    wait_for("the second Git is still running", || !alive(&pids[1]));
}
