use super::{ReplayKind, ReplayOf, WHO, folder, parents, prepared};
use crate::{
    Oid, RepositoryError,
    git::{self, Merging, WriteDeadline, listed_paths},
    write::{Repo, merge},
};
use std::collections::BTreeSet;

/// The empty tree stands in for a root commit's missing parent.
const EMPTY_TREE_SHA1: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const EMPTY_TREE_SHA256: &str = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";

impl ReplayOf {
    /// A rebase applies each commit as a cherry-pick onto HEAD, with the same sides
    /// and the same conflict labels, so a rebase step shares this simulation, its
    /// memo, and its resolution journal.
    pub(in crate::write) const fn picking(commit: Oid) -> Self {
        Self {
            kind: ReplayKind::CherryPick,
            commit,
        }
    }

    /// `merge-tree`'s (base, theirs). A pick merges the commit's change onto
    /// HEAD, and a revert merges the opposite change.
    pub(in crate::write) fn sides(
        &self,
        repo: &Repo,
        deadline: WriteDeadline,
    ) -> Result<(String, String), RepositoryError> {
        let parent = parents(repo, &self.commit, deadline.reads())?
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                if repo.null_oid.len() == EMPTY_TREE_SHA1.len() {
                    EMPTY_TREE_SHA1.to_owned()
                } else {
                    EMPTY_TREE_SHA256.to_owned()
                }
            });
        let commit = self.commit.as_str().to_owned();
        Ok(match self.kind {
            ReplayKind::CherryPick => (parent, commit),
            ReplayKind::Revert => (commit, parent),
        })
    }
}

pub(in crate::write) struct Simulated {
    pub(super) tree: Oid,
    pub(in crate::write) conflicted: BTreeSet<String>,
}

impl Simulated {
    /// `None` when a path is not UTF-8, which L1 Git cannot name.
    pub(super) fn footprint(
        &self,
        repo: &Repo,
        head: &Oid,
        deadline: WriteDeadline,
    ) -> Result<Option<Vec<String>>, RepositoryError> {
        let changed = git::read(
            &repo.root,
            &[
                "diff-tree",
                "-r",
                "--no-renames",
                "--name-only",
                "-z",
                head.as_str(),
                self.tree.as_str(),
            ],
            deadline.reads(),
        )?;
        Ok(
            listed_paths(&changed)
                .map(|changed| self.conflicted.union(&changed).cloned().collect()),
        )
    }

    /// The paths the result writes that HEAD does not track. `git cherry-pick`
    /// overwrites an ignored file at one of them, silently. A conflicted path HEAD
    /// does not track is one of them, because the tree holds it.
    pub(super) fn added(
        &self,
        repo: &Repo,
        head: &Oid,
        deadline: WriteDeadline,
    ) -> Result<Vec<String>, RepositoryError> {
        merge::names(
            repo,
            WHO,
            &[
                "diff-tree",
                "-r",
                "--no-renames",
                "--diff-filter=A",
                "--name-only",
                "-z",
                head.as_str(),
                self.tree.as_str(),
            ],
            deadline,
        )
    }
}

/// Touches neither the index nor the worktree. `None` when `merge-tree` cannot
/// answer, as when a partial clone lacks a blob.
pub(in crate::write) fn simulate(
    repo: &Repo,
    merge_base: Option<&str>,
    head: &Oid,
    theirs: &str,
    deadline: WriteDeadline,
) -> Result<Option<Simulated>, RepositoryError> {
    let merged = git::merge_tree(
        &repo.root,
        merge_base,
        head.as_str(),
        theirs,
        Merging::AsConfigured,
        deadline.reads(),
    )?;
    Ok(merged.map(|(tree, conflicted)| Simulated { tree, conflicted }))
}

pub(in crate::write) struct Paths {
    pub(in crate::write) footprint: Vec<String>,
    pub(in crate::write) conflicted: Vec<String>,
}

/// The conflicted paths and every path the simulated result changes, under the names
/// Git really gives them. Nothing here reads the index, so a staged edit the operation
/// did not make stays outside, which is what lets Abort refuse to drop it. `merge-tree`
/// runs custom merge drivers, so each (kind, commit, HEAD) runs it once, and the memo
/// keeps the answer. Losing the memo costs one more run.
pub(in crate::write) fn paths(
    repo: &Repo,
    of: &ReplayOf,
    head: &Oid,
    deadline: WriteDeadline,
) -> Result<Option<Paths>, RepositoryError> {
    let folder = folder(repo, of, head);
    let (footprint_memo, conflicted_memo) = (
        folder.join("footprint.json"),
        folder.join("conflicted.json"),
    );
    if let (Ok(Some(footprint)), Ok(Some(conflicted))) = (
        merge::read::<Vec<String>>(&footprint_memo),
        merge::read::<Vec<String>>(&conflicted_memo),
    ) {
        return Ok(Some(Paths {
            footprint,
            conflicted,
        }));
    }
    let (base, theirs) = of.sides(repo, deadline)?;
    let Some(simulated) = simulate(repo, Some(&base), head, &theirs, deadline)? else {
        return Ok(None);
    };
    let Some(footprint) = simulated.footprint(repo, head, deadline)? else {
        return Ok(None);
    };
    let named = |paths: BTreeSet<String>| -> Result<Vec<String>, RepositoryError> {
        Ok(real_names(repo, of, head, paths, deadline)?
            .into_iter()
            .collect())
    };
    let paths = Paths {
        footprint: named(footprint.into_iter().collect())?,
        conflicted: named(simulated.conflicted)?,
    };
    let _ = prepared(repo, of, head).and_then(|_| {
        merge::persist(&footprint_memo, &paths.footprint)?;
        merge::persist(&conflicted_memo, &paths.conflicted)
    });
    Ok(Some(paths))
}

/// One step of a rebase that has not run yet.
pub(in crate::write) struct Picked {
    /// The tree the step leaves, conflicted or not.
    pub(in crate::write) tree: Oid,
    /// Every path the step writes.
    pub(in crate::write) written: Vec<String>,
    /// The paths Git stops on.
    pub(in crate::write) conflicted: Vec<String>,
}

/// `commit` picked onto `head`, a commit or a tree, with paths under the names Git
/// gives them. Nothing is memoized, because `head` is often a tree no commit has.
/// `None` when `merge-tree` cannot answer.
pub(in crate::write) fn pick_onto(
    repo: &Repo,
    commit: &Oid,
    head: &Oid,
    deadline: WriteDeadline,
) -> Result<Option<Picked>, RepositoryError> {
    let of = ReplayOf::picking(commit.clone());
    let (base, theirs) = of.sides(repo, deadline)?;
    let Some(simulated) = simulate(repo, Some(&base), head, &theirs, deadline)? else {
        return Ok(None);
    };
    let Some(written) = simulated.footprint(repo, head, deadline)? else {
        return Ok(None);
    };
    let named = |paths: BTreeSet<String>| -> Result<Vec<String>, RepositoryError> {
        Ok(real_names(repo, &of, head, paths, deadline)?
            .into_iter()
            .collect())
    };
    Ok(Some(Picked {
        written: named(written.into_iter().collect())?,
        conflicted: named(simulated.conflicted)?,
        tree: simulated.tree,
    }))
}

pub(super) fn footprint(
    repo: &Repo,
    of: &ReplayOf,
    head: &Oid,
    deadline: WriteDeadline,
) -> Result<Option<Vec<String>>, RepositoryError> {
    Ok(paths(repo, of, head, deadline)?.map(|paths| paths.footprint))
}

/// A path Git renames to avoid a clash is `<path>~<label>`. `merge-tree` labels it with
/// the commit ID it was given, and a real pick or revert with what this builds. If HEAD
/// already tracks that name, Git adds a suffix, so that file is the user's own and stays
/// out. Finish and Abort then refuse and name the path, and the terminal can end it.
pub(super) fn real_names(
    repo: &Repo,
    of: &ReplayOf,
    head: &Oid,
    paths: BTreeSet<String>,
    deadline: WriteDeadline,
) -> Result<BTreeSet<String>, RepositoryError> {
    if !paths.iter().any(|path| path.contains('~')) {
        return Ok(paths);
    }
    let (_, theirs) = of.sides(repo, deadline)?;
    let short = git::line(&git::read(
        &repo.root,
        &["rev-parse", "--short", of.commit.as_str()],
        deadline.reads(),
    )?);
    let message = git::read(
        &repo.root,
        &["show", "-s", "--format=%B", of.commit.as_str()],
        deadline.reads(),
    )?;
    let message = git::text(&message);
    let subject = message.lines().next().unwrap_or_default().replace('/', "_");
    let label = match of.kind {
        ReplayKind::CherryPick => format!("{short} ({subject})"),
        ReplayKind::Revert => format!("parent of {short} ({subject})"),
    };
    paths
        .into_iter()
        .map(|path| {
            let name = match path.rsplit_once('~') {
                Some((stem, side)) if side == head.as_str() => format!("{stem}~HEAD"),
                Some((stem, side)) if side == theirs => format!("{stem}~{label}"),
                Some(_) | None => return Ok(path),
            };
            let tracked = git::read(
                &repo.root,
                &[
                    "--literal-pathspecs",
                    "ls-tree",
                    "--name-only",
                    "-z",
                    head.as_str(),
                    "--",
                    &name,
                ],
                deadline.reads(),
            )?;
            Ok(if tracked.is_empty() { name } else { path })
        })
        .collect()
}
