use l1_git_core::{HISTORY_MATCH_LIMIT, HistoryMatches, search_history, snapshot_with_history};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::TempDir;

fn git(path: &Path, args: &[&str], input: &[u8]) -> String {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let mut child = command
        .arg("-C")
        .arg(path)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Ada")
        .env("GIT_AUTHOR_EMAIL", "ada@example.test")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_COMMITTER_EMAIL", "ada@example.test")
        .env("GIT_AUTHOR_DATE", "1700000000 +0000")
        .env("GIT_COMMITTER_DATE", "1700000000 +0000")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end_matches('\n')
        .to_owned()
}

struct Fixture {
    directory: TempDir,
    repo: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repo = directory.path().join("repo");
        fs::create_dir(&repo).unwrap();
        let fixture = Self { directory, repo };
        fixture.git(&["init", "--initial-branch=main"]);
        fixture.git(&["config", "core.hooksPath", "/dev/null"]);
        fixture
    }

    fn path(&self) -> &str {
        self.repo.to_str().unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.repo, args, b"")
    }

    /// Commits `message` read from stdin, which Git on macOS does not
    /// recompose the way it does arguments.
    fn commit(&self, message: &[&str]) -> String {
        git(
            &self.repo,
            &["commit", "--allow-empty", "--file=-"],
            message.join("\n\n").as_bytes(),
        );
        self.git(&["rev-parse", "HEAD"])
    }

    fn search(&self, query: &str) -> Vec<(String, usize)> {
        let found = search_history(self.path(), query).unwrap();
        assert!(!found.more);
        found
            .matches
            .into_iter()
            .map(|found| (found.oid.as_str().to_owned(), found.position))
            .collect()
    }

    fn history(&self) -> Vec<String> {
        let snapshot = snapshot_with_history(self.path(), 1_000).unwrap();
        assert!(!snapshot.history_truncated);
        snapshot
            .commits
            .into_iter()
            .map(|commit| commit.oid)
            .collect()
    }
}

#[test]
fn positions_are_snapshot_indexes_across_merges_branches_tags_and_worktrees() {
    let fixture = Fixture::new();
    for index in 0..3 {
        fixture.commit(&[&format!("main {index}")]);
    }
    fixture.git(&["checkout", "-b", "feature"]);
    for index in 0..3 {
        fixture.commit(&[&format!("feature {index}")]);
    }
    fixture.git(&["checkout", "main"]);
    fixture.commit(&["main after fork"]);
    fixture.git(&["merge", "--no-ff", "feature", "-m", "merge feature"]);
    fixture.git(&["tag", "v1"]);
    fixture.git(&["checkout", "-b", "topic", "HEAD~2"]);
    fixture.commit(&["topic work"]);
    fixture.git(&["checkout", "main"]);
    fixture.commit(&["main tip"]);
    fixture.git(&["checkout", "-b", "release", "v1"]);
    fixture.commit(&["tagged only"]);
    fixture.git(&["tag", "r1"]);
    fixture.git(&["checkout", "main"]);
    fixture.git(&["branch", "-D", "release"]);
    let detached = fixture.directory.path().join("detached");
    fixture.git(&[
        "worktree",
        "add",
        "--detach",
        detached.to_str().unwrap(),
        "topic",
    ]);
    git(
        &detached,
        &["commit", "--allow-empty", "-m", "detached worktree"],
        b"",
    );

    let history = fixture.history();
    assert_eq!(history.len(), 12);
    let everything: Vec<_> = history
        .iter()
        .enumerate()
        .map(|(position, oid)| (oid.clone(), position))
        .collect();
    assert_eq!(fixture.search("ada@example"), everything);

    let features: Vec<_> = everything
        .iter()
        .filter(|(oid, _)| {
            fixture
                .git(&["log", "-1", "--format=%s", oid])
                .contains("feature")
        })
        .cloned()
        .collect();
    assert_eq!(features.len(), 4);
    assert_eq!(fixture.search("FEATURE"), features);
}

#[test]
fn finds_a_word_only_in_the_message_body() {
    let fixture = Fixture::new();
    fixture.commit(&["unrelated"]);
    let fix = fixture.commit(&[
        "fix: keep the window",
        "Stops the frobnicator from spinning.",
    ]);
    fixture.commit(&["later"]);
    assert_eq!(fixture.search("Frobnicator"), [(fix, 1)]);
    assert_eq!(
        fixture.search("frobnicator from"),
        fixture.search("FROBNICATOR")
    );
}

#[test]
fn composed_and_decomposed_accents_match_either_way() {
    let fixture = Fixture::new();
    let composed = fixture.commit(&["chore: rename the Caf\u{e9} fixture"]);
    let decomposed = fixture.commit(&["docs: Rene\u{301}e's notes"]);
    assert_eq!(fixture.search("CAFE\u{301}"), [(composed, 1)]);
    assert_eq!(fixture.search("ren\u{e9}e"), [(decomposed, 0)]);
}

#[test]
fn matches_an_id_only_at_its_start() {
    let fixture = Fixture::new();
    let first = fixture.commit(&["first"]);
    fixture.commit(&["second"]);
    assert_eq!(
        fixture.search(&format!("  {}  ", first[..7].to_uppercase())),
        [(first.clone(), 1)]
    );
    assert_eq!(fixture.search(&first[1..12]), []);
}

#[test]
fn stops_at_the_limit_and_says_more_match() {
    let fixture = Fixture::new();
    let mut stream = String::new();
    for index in 0..=HISTORY_MATCH_LIMIT + 1 {
        let message = if index == HISTORY_MATCH_LIMIT + 1 {
            "the newest commit".to_owned()
        } else {
            format!("needle {index}")
        };
        stream.push_str(&format!(
            "commit refs/heads/main\ncommitter Ada <ada@example.test> 1700000000 +0000\ndata {}\n{message}\n",
            message.len()
        ));
    }
    git(
        &fixture.repo,
        &["fast-import", "--quiet"],
        stream.as_bytes(),
    );
    let HistoryMatches { matches, more } = search_history(fixture.path(), "needle").unwrap();
    assert!(more);
    assert_eq!(matches.len(), HISTORY_MATCH_LIMIT);
    assert_eq!(matches[0].position, 1);
    assert_eq!(matches.last().unwrap().position, HISTORY_MATCH_LIMIT);
    let found = search_history(fixture.path(), "newest").unwrap();
    assert_eq!((found.matches.len(), found.more), (1, false));
}

#[test]
fn a_blank_query_matches_nothing_without_running_git() {
    let fixture = Fixture::new();
    fixture.commit(&["first"]);
    assert_eq!(fixture.search(""), []);
    assert_eq!(fixture.search("  \t "), []);
    let missing = fixture.directory.path().join("missing");
    let found = search_history(missing.to_str().unwrap(), " ").unwrap();
    assert_eq!((found.matches.len(), found.more), (0, false));
    assert!(search_history(missing.to_str().unwrap(), "first").is_err());
}
