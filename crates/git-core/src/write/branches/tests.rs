use super::*;
use crate::{Coordinator, Expect, Limits, Operation, git::LocalWrite};
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let output = command.arg("-C").arg(root).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}");
    git::line(&output.stdout)
}

#[test]
fn a_delete_stopped_after_git_keeps_its_entry_and_its_commits() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap().join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "--quiet", "--initial-branch=main"]);
    for (key, value) in [
        ("user.name", "Ada"),
        ("user.email", "ada@example.test"),
        ("core.hooksPath", "/dev/null"),
    ] {
        git(&root, &["config", key, value]);
    }
    git(&root, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
    git(&root, &["switch", "--quiet", "-c", "topic"]);
    git(
        &root,
        &["commit", "--quiet", "--allow-empty", "-m", "only on topic"],
    );
    git(&root, &["switch", "--quiet", "main"]);
    git(&root, &["config", "branch.topic.merge", "refs/heads/topic"]);
    let tip = BranchTip {
        reference: BranchRef::try_from("refs/heads/topic".to_owned()).unwrap(),
        oid: Oid::try_from(git(&root, &["rev-parse", "topic"])).unwrap(),
    };
    let operation = Operation::DeleteBranch {
        branch: tip.clone(),
    };
    let path = root.to_str().unwrap();
    let coordinator = Coordinator::new(Limits::default(), directory.path().join("undo"));

    coordinator
        .locked(
            path,
            LocalWrite::DeleteBranch,
            |repo, store, log, deadline| {
                let before = Listing::read(&repo, deadline.reads())?.slot(&tip.reference)?;
                let txn = RefTxn::begin(&repo, deadline)?;
                let (_, _, recorded) = store.record_with(&repo, &log, &operation, |entry| {
                    entry.keep_branch(txn.runner(), &tip.oid, "topic")?;
                    Ok(BranchChange {
                        before: vec![before],
                        after: None,
                    })
                })?;
                run_delete(&txn, &tip)?;
                std::mem::forget(recorded);
                Ok(())
            },
        )
        .unwrap();
    git(&root, &["reflog", "expire", "--expire=now", "--all"]);
    git(&root, &["gc", "--quiet", "--prune=now"]);

    let history = coordinator.undo_history(path).unwrap();
    assert_eq!(
        history.undo.unwrap().operation,
        operation,
        "history discovery settles the stopped write"
    );
    let head = repository::head(&root, Deadline::of(git::LocalRead::Refs)).unwrap();
    let made = coordinator
        .write(
            path,
            &Operation::CreateBranch {
                name: "later".to_owned(),
                at: Start::Commit {
                    oid: Oid::try_from(git(&root, &["rev-parse", "HEAD"])).unwrap(),
                },
            },
            &Expect { head },
        )
        .unwrap();
    coordinator.undo(path, made.id).unwrap();
    let kept = coordinator.undo_history(path).unwrap().undo.unwrap();
    assert_eq!(kept.operation, operation);
    coordinator.undo(path, kept.id).unwrap();
    assert_eq!(
        git(&root, &["log", "--format=%s", "topic"]),
        "only on topic\nbase"
    );
    assert_eq!(
        git(&root, &["config", "branch.topic.merge"]),
        "refs/heads/topic"
    );
}
