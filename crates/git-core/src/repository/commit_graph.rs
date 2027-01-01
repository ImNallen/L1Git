use super::snapshot_within;
use crate::{
    Coordinator, RepositoryError, RepositorySnapshot,
    git::{self, LocalRead, LocalWrite, WriteDeadline},
    sync::lock_ignoring_poison,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
};

/// The roots whose commit-graph this process has checked, and whether the
/// background write that started is still running.
static CHECKED: Mutex<BTreeMap<PathBuf, GraphWrite>> = Mutex::new(BTreeMap::new());
static ENDED: Condvar = Condvar::new();

#[derive(Clone, Copy, PartialEq, Eq)]
enum GraphWrite {
    Running,
    Ended,
}

struct EndsOnDrop(PathBuf);

impl Drop for EndsOnDrop {
    fn drop(&mut self) {
        lock_ignoring_poison(&CHECKED).insert(self.0.clone(), GraphWrite::Ended);
        ENDED.notify_all();
    }
}

impl Coordinator {
    /// Reads the snapshot, then writes a commit-graph in the background the
    /// first time a repository without one opens. Without it, `--topo-order`
    /// parses every commit before printing the first, which takes seconds in
    /// a large repository. A fresh clone has none, and fetches never write
    /// one, so only Git's own maintenance ever would.
    pub fn snapshot(
        &self,
        path: &str,
        history: usize,
    ) -> Result<RepositorySnapshot, RepositoryError> {
        let snapshot = snapshot_within(path, history, self.deadline(LocalRead::Snapshot))?;
        let root = PathBuf::from(&snapshot.root);
        let mut first = false;
        lock_ignoring_poison(&CHECKED)
            .entry(root.clone())
            .or_insert_with(|| {
                first = true;
                GraphWrite::Running
            });
        if first {
            let deadline = self.write_deadline(LocalWrite::WriteCommitGraph);
            let writing = EndsOnDrop(root);
            self.refresh_later(move |_| {
                let _ = write_if_missing(&writing.0, deadline);
            });
        }
        Ok(snapshot)
    }

    /// Blocks until the write that opening `root` started has ended, whether
    /// or not it wrote a commit-graph. `root` is a snapshot's own root, and
    /// one that never opened has nothing to wait for.
    pub fn wait_for_commit_graph(&self, root: &str) {
        drop(ENDED.wait_while(lock_ignoring_poison(&CHECKED), |checked| {
            checked.get(Path::new(root)) == Some(&GraphWrite::Running)
        }));
    }
}

/// Whether a commit-graph is on disk and `core.commitGraph` is not false.
/// Without that graph, Git's `--topo-order` parses every reachable commit
/// before it prints one.
pub(super) fn ready(root: &Path, deadline: crate::git::Deadline) -> Result<bool, RepositoryError> {
    Ok(git::config_flag(root, "core.commitGraph", true, deadline)? && present(root, deadline)?)
}

fn present(root: &Path, deadline: crate::git::Deadline) -> Result<bool, RepositoryError> {
    let paths = git::read(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects/info/commit-graph",
            "--git-path",
            "objects/info/commit-graphs/commit-graph-chain",
        ],
        deadline,
    )?;
    Ok(paths
        .split(|byte| *byte == b'\n')
        .filter(|path| !path.is_empty())
        .any(|path| Path::new(&git::text(path)).is_file()))
}

/// Writes one layer of a split commit-graph, as `git maintenance` does,
/// unless the repository has a commit-graph or turned them off. Git takes a
/// lock for it, so a `git gc` running beside it makes it fail harmlessly. In
/// a shallow clone Git writes nothing.
fn write_if_missing(root: &Path, deadline: WriteDeadline) -> Result<(), RepositoryError> {
    let reads = deadline.reads();
    if present(root, reads)? || !git::config_flag(root, "core.commitGraph", true, reads)? {
        return Ok(());
    }
    git::read(
        root,
        &[
            "commit-graph",
            "write",
            "--reachable",
            "--split",
            "--no-progress",
        ],
        reads,
    )
    .map(drop)
}
