// One L1 Git action per run, for finding2_powercut.sh.
//   powercut <undo folder> <repo> setup | discard | undo | redo | stage | recover
use l1_git_core::{Coordinator, Expect, Limits, Operation, StatusEntry, worktree_status};
use std::{fs, path::Path, process::Command};

const TRACKED: &str = "work on a tracked file\n";
const UNTRACKED: &str = "work on an untracked file\n";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, undo_dir, repo, action] = &args[..] else {
        panic!("powercut <undo folder> <repo> <action>")
    };
    let root = Path::new(repo);
    let l1 = Coordinator::new(Limits::default(), undo_dir);
    let pick = |names: &[&str]| {
        let status = worktree_status(repo).unwrap();
        let entries: Vec<StatusEntry> = status
            .entries
            .into_iter()
            .filter(|entry| {
                names.contains(&serde_json::to_value(entry).unwrap()["path"].as_str().unwrap())
            })
            .collect();
        assert_eq!(entries.len(), names.len());
        (entries, Expect { head: status.head })
    };
    let stage = |name: &str| {
        fs::write(root.join(name), "x\n").unwrap();
        let (entries, expect) = pick(&[name]);
        l1.write(repo, &Operation::StageFiles { entries }, &expect)
    };
    match action.as_str() {
        "setup" => {
            fs::create_dir_all(root).unwrap();
            git(root, &["init", "-q", "-b", "main"]);
            git(root, &["config", "user.name", "Ada"]);
            git(root, &["config", "user.email", "ada@example.test"]);
            fs::write(root.join("tracked"), "one\n").unwrap();
            fs::create_dir(root.join("folder")).unwrap();
            fs::write(root.join("folder/deleted"), "one\n").unwrap();
            git(root, &["add", "-A"]);
            git(root, &["commit", "-qm", "initial"]);
            fs::write(root.join("tracked"), TRACKED).unwrap();
            fs::write(root.join("untracked"), UNTRACKED).unwrap();
            fs::remove_file(root.join("folder/deleted")).unwrap();
        }
        "discard" => {
            let (entries, expect) = pick(&["folder/deleted", "tracked", "untracked"]);
            l1.write(repo, &Operation::Discard { entries }, &expect)
                .unwrap();
        }
        "discard-deletion" => {
            let (entries, expect) = pick(&["folder/deleted"]);
            l1.write(repo, &Operation::Discard { entries }, &expect)
                .unwrap();
        }
        "undo" => {
            let next = l1.undo_history(repo).unwrap().undo.unwrap();
            l1.undo(repo, next.id).unwrap();
        }
        "redo" => {
            let next = l1.undo_history(repo).unwrap().redo.unwrap();
            l1.redo(repo, next.id).unwrap();
        }
        "stage" => {
            stage("other").unwrap();
        }
        // What you would do after the restart: another write, then Undo until
        // the history is empty. Git's own files can be damaged by the cut, so
        // the write can fail.
        "recover" => {
            let _ = stage("later");
            let mut stopped = String::new();
            loop {
                let undone = l1
                    .undo_history(repo)
                    .and_then(|history| history.undo.map(|next| l1.undo(repo, next.id)).transpose());
                match undone {
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(error) => {
                        stopped = error.message;
                        break;
                    }
                }
            }
            let holds = |name: &str, work: &str| {
                fs::read_to_string(root.join(name)).is_ok_and(|text| text == work)
            };
            let kept = holds("tracked", TRACKED)
                && holds("untracked", UNTRACKED)
                && !root.join("folder/deleted").exists();
            println!("{} {stopped}", if kept { "kept" } else { "LOST" });
        }
        _ => panic!("no action {action}"),
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = Command::new("git").arg("-C").arg(root).args(args).status();
    assert!(status.unwrap().success(), "git {args:?}");
}
