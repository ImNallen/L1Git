use super::MergeSession;
use crate::{
    ErrorKind, Oid, RepositoryError, StatusEntry,
    git::{self, WriteDeadline},
    status::{self, Untracked},
    write::{MergeTxn, Repo, index, txn::Runner},
};
use std::collections::BTreeSet;

pub(crate) fn refused(message: impl Into<String>) -> RepositoryError {
    RepositoryError::new(ErrorKind::Conflict, message)
}

pub(crate) fn unresolved(entries: &[StatusEntry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| {
            if let StatusEntry::Unmerged { path, .. } = entry {
                Some(path.clone())
            } else {
                None
            }
        })
        .collect()
}

pub(crate) fn staged_tree(repo: &Repo, deadline: WriteDeadline) -> Result<Oid, RepositoryError> {
    let txn = MergeTxn::begin(repo, deadline)?;
    let bytes = txn
        .runner()
        .git(&["write-tree"])
        .run(deadline)?
        .succeeded()?;
    Oid::try_from(git::line(&bytes)).map_err(|_| git::malformed())
}

pub(crate) fn config(
    repo: &Repo,
    key: &str,
    deadline: WriteDeadline,
) -> Result<Vec<String>, RepositoryError> {
    let ran = git::run(
        &repo.root,
        &["config", "--null", "--get-all", key],
        deadline.reads(),
    )?;
    if !ran.status.success() && ran.status.code() != Some(1) {
        return Err(git::malformed());
    }
    nul_strings(&ran.stdout, git::malformed)
}

pub(crate) fn ancestor(
    repo: &Repo,
    left: &Oid,
    right: &Oid,
    deadline: WriteDeadline,
) -> Result<bool, RepositoryError> {
    let ran = git::run(
        &repo.root,
        &["merge-base", "--is-ancestor", left.as_str(), right.as_str()],
        deadline.reads(),
    )?;
    match ran.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(git::malformed()),
    }
}

pub(super) fn safe_index(repo: &Repo, deadline: WriteDeadline) -> Result<(), RepositoryError> {
    safe_index_for(repo, "Merge", deadline)
}

pub(crate) fn safe_index_for(
    repo: &Repo,
    who: &str,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    if repo.index.with_extension("lock").exists() {
        return Err(refused(
            "Another Git process owns index.lock. Wait for it to finish.",
        ));
    }
    let (rows, _) = index::read_worktree(&repo.root, deadline.reads())?;
    ordinary_index(&rows, who)?;
    if git::config_flag(&repo.root, "core.sparseCheckout", false, deadline.reads())? {
        return Err(refused(format!("{who} does not support sparse checkout.")));
    }
    Ok(())
}

pub(super) fn ordinary_index(rows: &index::Rows, who: &str) -> Result<(), RepositoryError> {
    if rows
        .values()
        .flatten()
        .any(|row| row.skip_worktree || row.assume_unchanged || row.intent_to_add)
    {
        return Err(refused(format!(
            "{who} needs an index without skip-worktree, assume-unchanged, or intent-to-add entries. Restore an ordinary index before starting or continuing."
        )));
    }
    Ok(())
}

pub(super) fn clean_tracked(repo: &Repo, deadline: WriteDeadline) -> Result<(), RepositoryError> {
    let (entries, _) = status::entries(&repo.root, Untracked::No, deadline.reads())?;
    if !entries.is_empty() {
        return Err(refused(format!(
            "Merge needs a clean tracked worktree and index. Commit or stash your changes to these paths first: {}.",
            paths(&entries).into_iter().collect::<Vec<_>>().join(", ")
        )));
    }
    Ok(())
}

pub(crate) fn names(
    repo: &Repo,
    who: &str,
    args: &[&str],
    deadline: WriteDeadline,
) -> Result<Vec<String>, RepositoryError> {
    nul_strings(&git::read(&repo.root, args, deadline.reads())?, || {
        refused(format!("{who} paths must be valid UTF-8."))
    })
}

pub(super) fn nul_strings(
    bytes: &[u8],
    on_bad: impl Fn() -> RepositoryError,
) -> Result<Vec<String>, RepositoryError> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|value| !value.is_empty())
        .map(|value| String::from_utf8(value.to_vec()).map_err(|_| on_bad()))
        .collect()
}

pub(super) fn refuse_untracked_collisions(
    repo: &Repo,
    source: &Oid,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    let incoming = names(
        repo,
        "Merge",
        &["ls-tree", "-r", "-z", "--name-only", source.as_str()],
        deadline,
    )?;
    let collisions = colliding_files(repo, "Merge", &incoming, deadline)?;
    if collisions.is_empty() {
        Ok(())
    } else {
        Err(refused(format!(
            "Preserve these untracked or ignored files before merging because they overlap the source tree: {}",
            collisions.join(", ")
        )))
    }
}

pub(crate) fn colliding_files(
    repo: &Repo,
    who: &str,
    incoming: &[String],
    deadline: WriteDeadline,
) -> Result<Vec<String>, RepositoryError> {
    colliding(repo, who, incoming, &[], deadline)
}

/// As `colliding_files`, and also any untracked or ignored file whose path is one
/// of `tails` or ends in `/` and one of them, for a write whose directory L1 Git
/// cannot name.
pub(crate) fn colliding(
    repo: &Repo,
    who: &str,
    incoming: &[String],
    tails: &[String],
    deadline: WriteDeadline,
) -> Result<Vec<String>, RepositoryError> {
    let fold = |paths: &[String]| -> Vec<String> {
        paths
            .iter()
            .map(|path| super::files::fold_for_any_disk(path))
            .collect()
    };
    let (incoming, tails) = (fold(incoming), fold(tails));
    // No exclude rules: ignored files need the same protection as other untracked files.
    let untracked = names(repo, who, &["ls-files", "--others", "-z"], deadline)?;
    Ok(untracked
        .into_iter()
        .filter(|path| {
            // Conservatively include aliases on case- or normalization-insensitive disks.
            let path = super::files::fold_for_any_disk(path.trim_end_matches('/'));
            incoming.iter().any(|target| {
                *target == path
                    || target.starts_with(&format!("{path}/"))
                    || path.starts_with(&format!("{target}/"))
            }) || tails.iter().any(|tail| {
                path.strip_suffix(tail.as_str())
                    .is_some_and(|above| above.is_empty() || above.ends_with('/'))
            })
        })
        .collect())
}

pub(super) fn paths(entries: &[StatusEntry]) -> BTreeSet<String> {
    entries
        .iter()
        .flat_map(|entry| match entry {
            StatusEntry::Renamed { path, original, .. } => vec![path.clone(), original.clone()],
            StatusEntry::Ordinary { path, .. }
            | StatusEntry::Unmerged { path, .. }
            | StatusEntry::Untracked { path } => vec![path.clone()],
        })
        .collect()
}

pub(super) fn within_footprint(
    session: &MergeSession,
    changed: BTreeSet<String>,
) -> Result<(), RepositoryError> {
    let outside: Vec<_> = changed
        .into_iter()
        .filter(|path| !session.footprint.contains(path))
        .collect();
    if !outside.is_empty() {
        return Err(refused(format!(
            "Preserve these tracked changes outside the merge before continuing: {}. L1 Git has not run Abort or changed the index.",
            outside.join(", ")
        )));
    }
    Ok(())
}
