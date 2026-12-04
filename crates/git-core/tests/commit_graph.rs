use l1_git_core::{Coordinator, Limits, Request, Response, run};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

fn git(root: &Path, args: &[&str]) -> String {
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
    String::from_utf8(output.stdout).unwrap()
}

struct Repo {
    _temp: TempDir,
    root: PathBuf,
    coordinator: Coordinator,
}

impl Repo {
    fn new(config: &[(&str, &str)]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "--quiet", "--initial-branch=main"]);
        for (key, value) in [
            ("user.name", "Ada"),
            ("user.email", "ada@example.test"),
            ("commit.gpgSign", "false"),
            ("core.hooksPath", "/dev/null"),
            ("maintenance.auto", "false"),
            ("gc.auto", "0"),
        ]
        .iter()
        .chain(config)
        {
            git(&root, &["config", key, value]);
        }
        for message in ["First", "Second", "Third"] {
            git(
                &root,
                &["commit", "--quiet", "--allow-empty", "-m", message],
            );
        }
        let coordinator = Coordinator::new(Limits::default(), temp.path().join("undo"));
        Self {
            _temp: temp,
            root,
            coordinator,
        }
    }

    fn open(&self, path: &Path) {
        let request = Request::Snapshot {
            path: path.to_str().unwrap().into(),
            history: 10,
        };
        let Response::Snapshot(snapshot) = run(&self.coordinator, request).unwrap() else {
            panic!("expected a snapshot");
        };
        assert_eq!(snapshot.commits.len(), 3);
        self.coordinator.wait_for_refreshes();
    }

    fn info(&self) -> PathBuf {
        self.root.join(".git/objects/info")
    }

    fn graph_files(&self) -> Vec<String> {
        let mut files: Vec<String> = fs::read_dir(self.info())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("commit-graph"))
            .collect();
        files.sort();
        files
    }
}

#[test]
fn opening_a_repository_without_a_commit_graph_writes_one_that_git_verifies() {
    let repo = Repo::new(&[]);
    assert!(repo.graph_files().is_empty());
    repo.open(&repo.root);
    assert_eq!(repo.graph_files(), ["commit-graphs"]);
    assert!(
        repo.info()
            .join("commit-graphs/commit-graph-chain")
            .is_file()
    );
    git(&repo.root, &["commit-graph", "verify"]);
}

#[test]
fn a_linked_worktree_writes_the_graph_its_repository_shares() {
    let repo = Repo::new(&[]);
    let linked = repo.root.parent().unwrap().join("linked");
    git(
        &repo.root,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            linked.to_str().unwrap(),
        ],
    );
    repo.open(&linked);
    assert!(
        repo.info()
            .join("commit-graphs/commit-graph-chain")
            .is_file()
    );
}

#[test]
fn an_existing_commit_graph_is_left_as_it_is() {
    let repo = Repo::new(&[]);
    git(&repo.root, &["commit-graph", "write", "--reachable"]);
    let written = fs::read(repo.info().join("commit-graph")).unwrap();
    repo.open(&repo.root);
    assert_eq!(repo.graph_files(), ["commit-graph"]);
    assert_eq!(fs::read(repo.info().join("commit-graph")).unwrap(), written);
}

#[test]
fn a_repository_that_turned_commit_graphs_off_gets_none() {
    let repo = Repo::new(&[("core.commitGraph", "false")]);
    repo.open(&repo.root);
    assert!(repo.graph_files().is_empty());
}
