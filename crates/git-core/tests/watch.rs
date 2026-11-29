use l1_git_core::{Area, Coordinator, Limits, RepositoryChange, Watch};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

fn git(root: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let output = command.arg("-C").arg(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn repository(root: &Path) {
    fs::create_dir_all(root).unwrap();
    git(root, &["init", "--quiet", "--initial-branch=main"]);
    for (key, value) in [
        ("user.name", "Ada"),
        ("user.email", "ada@example.test"),
        ("commit.gpgSign", "false"),
        ("maintenance.auto", "false"),
        ("gc.auto", "0"),
    ] {
        git(root, &["config", key, value]);
    }
}

/// Longer than the watcher's quiet delay, so a burst has surely ended.
const SETTLED: Duration = Duration::from_millis(1500);
const ARRIVAL: Duration = Duration::from_secs(15);

/// Every change that arrives until none has for `SETTLED`, waiting at most
/// `first` for the first.
fn burst(changes: &mpsc::Receiver<RepositoryChange>, first: Duration) -> Vec<RepositoryChange> {
    let mut seen = Vec::new();
    let mut wait = first;
    while let Ok(change) = changes.recv_timeout(wait) {
        seen.push(change);
        wait = SETTLED;
    }
    seen
}

fn one(changes: &mpsc::Receiver<RepositoryChange>, what: &str) -> Vec<Area> {
    let seen = burst(changes, ARRIVAL);
    assert_eq!(seen.len(), 1, "{what}: {seen:?}");
    seen.into_iter().next().unwrap().areas
}

#[test]
fn outside_edits_commits_branches_and_rebases_each_arrive_as_one_change() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    repository(&root);
    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    fs::write(root.join("a.txt"), "one\n").unwrap();
    git(&root, &["add", ".gitignore", "a.txt"]);
    git(&root, &["commit", "--quiet", "-m", "Initial"]);
    fs::create_dir_all(root.join("target")).unwrap();
    repository(&root.join("vendor/lib"));
    let coordinator = Arc::new(Coordinator::new(Limits::default(), base.join("undo")));
    let (sender, changes) = mpsc::channel();
    let watch = Watch::new(Arc::clone(&coordinator), move |change| {
        let _ = sender.send(change);
    });
    let named = root.to_str().unwrap().to_owned();
    watch.set(vec![named.clone()]);

    // The watch starts on its own thread. Touch an untracked file until it
    // reports, then let that settle.
    let until = Instant::now() + ARRIVAL;
    loop {
        fs::write(root.join("probe.txt"), format!("{:?}\n", Instant::now())).unwrap();
        if let Ok(change) = changes.recv_timeout(Duration::from_millis(500)) {
            // FSEvents can also report the setup's last commit.
            assert_eq!(change.root, named);
            assert!(change.areas.contains(&Area::Files), "{change:?}");
            break;
        }
        assert!(Instant::now() < until, "the watch never reported");
    }
    burst(&changes, SETTLED);

    fs::write(root.join("a.txt"), "two\n").unwrap();
    assert_eq!(one(&changes, "a file edit"), [Area::Files]);

    // An editor that writes a temp file and renames it over the target.
    fs::write(root.join(".a.txt.tmp"), "three\n").unwrap();
    fs::rename(root.join(".a.txt.tmp"), root.join("a.txt")).unwrap();
    assert_eq!(one(&changes, "a rename over a file"), [Area::Files]);

    git(&root, &["commit", "--quiet", "-am", "Two"]);
    let areas = one(&changes, "git commit");
    assert!(areas.contains(&Area::Refs), "{areas:?}");
    assert!(areas.contains(&Area::Index), "{areas:?}");

    git(&root, &["checkout", "--quiet", "-b", "topic"]);
    let areas = one(&changes, "git checkout -b");
    assert!(areas.contains(&Area::Refs), "{areas:?}");

    let state = root.join(".git/rebase-merge");
    fs::create_dir(&state).unwrap();
    fs::write(state.join("head-name"), "refs/heads/topic\n").unwrap();
    fs::write(state.join("msgnum"), "1\n").unwrap();
    assert_eq!(one(&changes, "a rebase starting"), [Area::Operation]);
    fs::remove_dir_all(&state).unwrap();
    assert_eq!(one(&changes, "a rebase ending"), [Area::Operation]);

    let linked = base.join("linked");
    git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "side",
            linked.to_str().unwrap(),
        ],
    );
    // Git marks the new worktree `locked` while it checks out, then unlocks
    // it, so a slow checkout can end a burst between the two.
    let seen = burst(&changes, ARRIVAL);
    assert!((1..=2).contains(&seen.len()), "git worktree add: {seen:?}");
    assert!(
        seen.iter()
            .all(|change| change.areas.contains(&Area::Worktrees)),
        "{seen:?}"
    );

    fs::write(root.join("target/out.o"), "built\n").unwrap();
    fs::write(root.join("vendor/lib/inner.txt"), "nested\n").unwrap();
    git(&root.join("vendor/lib"), &["add", "inner.txt"]);
    assert_eq!(
        burst(&changes, SETTLED),
        [],
        "ignored and nested repository changes"
    );

    watch.set(vec![]);
    burst(&changes, SETTLED);
    fs::write(root.join("a.txt"), "after\n").unwrap();
    assert_eq!(burst(&changes, SETTLED), [], "a root that left the set");
    watch.stop();
}

/// Watches `roots` and waits until a write to `probe`, a file in the first
/// root's working tree, reports, then lets that settle.
fn watching(
    coordinator: &Arc<Coordinator>,
    roots: &[&Path],
    probe: &Path,
) -> (Watch, mpsc::Receiver<RepositoryChange>) {
    let (sender, changes) = mpsc::channel();
    let watch = Watch::new(Arc::clone(coordinator), move |change| {
        let _ = sender.send(change);
    });
    watch.set(
        roots
            .iter()
            .map(|root| root.to_str().unwrap().to_owned())
            .collect(),
    );
    let until = Instant::now() + ARRIVAL;
    loop {
        fs::write(probe, format!("{:?}\n", Instant::now())).unwrap();
        if changes.recv_timeout(Duration::from_millis(500)).is_ok() {
            break;
        }
        assert!(Instant::now() < until, "the watch never reported");
    }
    fs::remove_file(probe).unwrap();
    burst(&changes, SETTLED);
    (watch, changes)
}

fn committed(root: &Path) {
    repository(root);
    fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["add", "a.txt"]);
    git(root, &["commit", "--quiet", "-m", "Initial"]);
}

#[test]
fn an_outside_branch_right_after_l1_git_reads_under_its_write_lock_arrives() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    committed(&root);
    let coordinator = Arc::new(Coordinator::new(Limits::default(), base.join("undo")));
    let (watch, changes) = watching(&coordinator, &[&root], &root.join("probe.txt"));
    let named = root.to_str().unwrap();
    // What the reread after an outside change reads, under the write lock.
    coordinator.undo_history(named).unwrap();
    coordinator.merge_state(named).unwrap();
    git(&root, &["branch", "made-outside"]);
    let areas = one(&changes, "git branch just after the reads");
    assert!(areas.contains(&Area::Refs), "{areas:?}");
    watch.stop();
}

#[test]
fn a_bare_repository_s_linked_worktree_sees_worktree_add_and_remove() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let seed = base.join("seed");
    committed(&seed);
    git(&seed, &["branch", "side"]);
    let bare = base.join("repo.git");
    git(
        &base,
        &[
            "clone",
            "--quiet",
            "--bare",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let one = base.join("one");
    git(
        &bare,
        &["worktree", "add", "--quiet", one.to_str().unwrap(), "main"],
    );
    let coordinator = Arc::new(Coordinator::new(Limits::default(), base.join("undo")));
    let (watch, changes) = watching(&coordinator, &[&one, &bare], &one.join("probe.txt"));
    let two = base.join("two");
    git(
        &bare,
        &["worktree", "add", "--quiet", two.to_str().unwrap(), "side"],
    );
    let seen = burst(&changes, ARRIVAL);
    assert!(
        !seen.is_empty()
            && seen
                .iter()
                .all(|change| change.areas.contains(&Area::Worktrees)),
        "git worktree add: {seen:?}"
    );
    git(&bare, &["worktree", "remove", two.to_str().unwrap()]);
    let seen = burst(&changes, ARRIVAL);
    assert!(
        seen.iter()
            .any(|change| change.areas.contains(&Area::Worktrees)),
        "git worktree remove: {seen:?}"
    );
    watch.stop();
}

#[cfg(target_os = "linux")]
#[test]
fn linux_watches_a_removed_and_recreated_folder_again() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    committed(&root);
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(root.join("docs/d.txt"), "d\n").unwrap();
    git(&root, &["add", "docs/d.txt"]);
    git(&root, &["commit", "--quiet", "-m", "Docs"]);
    git(&root, &["branch", "side"]);
    git(&root, &["branch", "third"]);
    let coordinator = Arc::new(Coordinator::new(Limits::default(), base.join("undo")));
    let (watch, changes) = watching(&coordinator, &[&root], &root.join("probe.txt"));
    fs::remove_dir_all(root.join("docs")).unwrap();
    assert_eq!(one(&changes, "rm -rf docs"), [Area::Files]);
    fs::create_dir(root.join("docs")).unwrap();
    assert_eq!(one(&changes, "mkdir docs"), [Area::Files]);
    fs::write(root.join("docs/d.txt"), "again\n").unwrap();
    assert_eq!(
        one(&changes, "a file in the recreated folder"),
        [Area::Files]
    );

    // Git removes .git/worktrees with the last linked worktree.
    let linked = base.join("linked");
    for _ in 0..2 {
        git(
            &root,
            &[
                "worktree",
                "add",
                "--quiet",
                linked.to_str().unwrap(),
                "side",
            ],
        );
        let seen = burst(&changes, ARRIVAL);
        assert!(
            seen.iter()
                .any(|change| change.areas.contains(&Area::Worktrees)),
            "git worktree add: {seen:?}"
        );
        git(&root, &["worktree", "remove", linked.to_str().unwrap()]);
        let seen = burst(&changes, ARRIVAL);
        assert!(
            seen.iter()
                .any(|change| change.areas.contains(&Area::Worktrees)),
            "git worktree remove: {seen:?}"
        );
        assert!(!root.join(".git/worktrees").exists());
    }
    let first = base.join("first");
    let second = base.join("second");
    git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            first.to_str().unwrap(),
            "side",
        ],
    );
    burst(&changes, ARRIVAL);
    git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            second.to_str().unwrap(),
            "third",
        ],
    );
    let seen = burst(&changes, ARRIVAL);
    assert!(
        seen.iter()
            .any(|change| change.areas.contains(&Area::Worktrees)),
        "a second linked worktree after .git/worktrees came back: {seen:?}"
    );
    watch.stop();
}

/// A repository that keeps its refs in reftable, with one commit, or `None`
/// when this Git cannot make one (before 2.45).
fn reftable(root: &Path) -> Option<()> {
    fs::create_dir_all(root).unwrap();
    let made = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "init",
            "--quiet",
            "--initial-branch=main",
            "--ref-format=reftable",
        ])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .unwrap();
    if !made.status.success() {
        eprintln!("skipped: this Git has no reftable");
        return None;
    }
    for (key, value) in [
        ("user.name", "Ada"),
        ("user.email", "ada@example.test"),
        ("commit.gpgSign", "false"),
        ("maintenance.auto", "false"),
        ("gc.auto", "0"),
    ] {
        git(root, &["config", key, value]);
    }
    fs::write(root.join("a.txt"), "one\n").unwrap();
    git(root, &["add", "a.txt"]);
    git(root, &["commit", "--quiet", "-m", "Initial"]);
    Some(())
}

#[test]
fn outside_branches_and_checkouts_in_a_reftable_repository_arrive() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    if reftable(&root).is_none() {
        return;
    }
    let linked = base.join("linked");
    git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "side",
            linked.to_str().unwrap(),
        ],
    );
    let coordinator = Arc::new(Coordinator::new(Limits::default(), base.join("undo")));
    let (watch, changes) = watching(&coordinator, &[&root], &root.join("probe.txt"));
    git(&root, &["branch", "made-outside"]);
    let areas = one(&changes, "git branch in a reftable repository");
    assert!(areas.contains(&Area::Refs), "{areas:?}");
    git(&root, &["tag", "v1"]);
    let areas = one(&changes, "git tag in a reftable repository");
    assert!(areas.contains(&Area::Refs), "{areas:?}");
    watch.stop();

    // A linked worktree keeps its HEAD in its own reftable stack.
    let (watch, changes) = watching(&coordinator, &[&linked], &linked.join("probe.txt"));
    git(&linked, &["checkout", "--quiet", "--detach"]);
    let seen = burst(&changes, ARRIVAL);
    assert!(
        seen.iter().any(|change| change.areas.contains(&Area::Refs)),
        "git checkout --detach in a linked worktree: {seen:?}"
    );
    watch.stop();
}

#[cfg(target_os = "linux")]
#[test]
fn linux_watches_a_folder_once_git_stops_ignoring_it() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("repo");
    committed(&root);
    let excludes = base.join("ignore");
    fs::write(&excludes, "gen/\n").unwrap();
    git(
        &root,
        &["config", "core.excludesFile", excludes.to_str().unwrap()],
    );
    fs::write(root.join(".gitignore"), "build/\ntarget/\n").unwrap();
    fs::write(root.join(".git/info/exclude"), "cache/\n").unwrap();
    git(&root, &["add", ".gitignore"]);
    git(&root, &["commit", "--quiet", "-m", "Ignore"]);
    // `side` tracks a file inside target/, which main ignores as a whole.
    git(&root, &["checkout", "--quiet", "-b", "side"]);
    fs::create_dir(root.join("target")).unwrap();
    fs::write(root.join("target/kept.txt"), "kept\n").unwrap();
    git(&root, &["add", "-f", "target/kept.txt"]);
    git(&root, &["commit", "--quiet", "-m", "Kept"]);
    git(&root, &["checkout", "--quiet", "main"]);
    for folder in ["build", "cache", "gen", "target"] {
        fs::create_dir_all(root.join(folder)).unwrap();
        fs::write(root.join(folder).join("x.o"), "built\n").unwrap();
    }
    let coordinator = Arc::new(Coordinator::new(Limits::default(), base.join("undo")));
    let (watch, changes) = watching(&coordinator, &[&root], &root.join("probe.txt"));

    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    assert_eq!(one(&changes, "an edit to .gitignore"), [Area::Files]);
    fs::write(root.join("build/new.txt"), "new\n").unwrap();
    assert_eq!(
        one(&changes, "a file in a folder .gitignore stopped ignoring"),
        [Area::Files]
    );

    fs::write(root.join(".git/info/exclude"), "").unwrap();
    burst(&changes, SETTLED);
    fs::write(root.join("cache/new.txt"), "new\n").unwrap();
    assert_eq!(
        one(&changes, "a file in a folder info/exclude stopped ignoring"),
        [Area::Files]
    );

    fs::write(&excludes, "").unwrap();
    burst(&changes, SETTLED);
    fs::write(root.join("gen/new.txt"), "new\n").unwrap();
    assert_eq!(
        one(
            &changes,
            "a file in a folder core.excludesFile stopped ignoring"
        ),
        [Area::Files]
    );

    git(&root, &["checkout", "--quiet", "side"]);
    burst(&changes, ARRIVAL);
    fs::write(root.join("target/kept.txt"), "edited\n").unwrap();
    assert_eq!(
        one(
            &changes,
            "a tracked file in a folder a checkout stopped ignoring"
        ),
        [Area::Files]
    );
    watch.stop();
}
