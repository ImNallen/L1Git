use super::snapshot_within;
use crate::{
    Coordinator, RepositoryError, RepositorySnapshot,
    git::{self, LocalRead, LocalWrite, WriteDeadline},
};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

/// The roots whose commit-graph this process has checked.
static CHECKED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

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
        let first = CHECKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(root.clone());
        if first {
            let deadline = self.write_deadline(LocalWrite::WriteCommitGraph);
            self.refresh_later(move |_| {
                let _ = write_if_missing(&root, deadline);
            });
        }
        Ok(snapshot)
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
