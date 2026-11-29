use super::{
    Applied, Direction, Expect, Repo, Restored, Writing,
    files::{self, Content, FileChange},
    index::{self, IndexChange, IndexEntry},
    resolution,
    store::{self, EntryObjects, Objects},
    txn::{Published, Txn},
};
use crate::{
    ConflictKeep, ConflictVersion, Mode, RepositoryError,
    git::{self, WriteDeadline},
};
use serde::{Deserialize, Serialize};
use std::fs;

mod classify;

pub(crate) use classify::{conflict_summary_within, whole_file_within};
use classify::{scope, whole};

const RESOLVE: files::Verb = files::Verb {
    verb: "resolve",
    verbing: "resolving",
    capital: "Resolve",
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Parent {
    Folder(Option<(u64, u64)>),
    Missing,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WholeChange {
    index: IndexChange,
    scope: Vec<Parent>,
    pub(super) file: FileChange,
}

impl WholeChange {
    pub(super) fn objects(&self) -> Objects {
        Objects::exact(self.index.objects())
    }
}

fn checkout_permissions(existing: Option<u32>, mode: Mode) -> u32 {
    #[cfg(unix)]
    {
        let base = existing.unwrap_or(0o644) & !0o111;
        if mode == Mode::Executable {
            base | ((base & 0o444) >> 2)
        } else {
            base
        }
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        existing.unwrap_or(0)
    }
}

enum Kept {
    Absent,
    File { bytes: Vec<u8>, permissions: u32 },
    Symlink { target: Vec<u8> },
}

pub(super) fn resolve(
    writing: &Writing<'_>,
    expect: &Expect,
    path: &str,
    version: &ConflictVersion,
    keep: ConflictKeep,
) -> Result<(Applied, Option<Published>), RepositoryError> {
    let Writing {
        repo,
        store,
        log,
        deadline,
        operation,
    } = writing;
    let mut txn = Txn::begin(repo, *deadline)?;
    let head = repo.head_as_seen(expect, *deadline)?;
    let seen = whole(repo, path, deadline.reads())?;
    if seen.version != *version {
        return Err(files::changed(path));
    }
    let before = index::read(&txn)?;
    if index::at(&before, path) != seen.rows {
        return Err(files::changed(path));
    }
    files::guard(&repo.root, &before, &[path], &RESOLVE)?;
    files::unchanged(&repo.root, path, &seen.stat)?;
    let side = match keep {
        ConflictKeep::Current => seen.current.as_ref(),
        ConflictKeep::Incoming => seen.incoming.as_ref(),
    }
    .map(|side| &side.row);
    if side.is_some() && seen.scope.contains(&Parent::Missing) {
        return Err(files::unsupported(format!(
            "The folder that holds {path} is missing. Restore the folder, or keep the side without the file."
        )));
    }
    let existing = fs::symlink_metadata(repo.root.join(path))
        .ok()
        .filter(fs::Metadata::is_file)
        .map(|metadata| files::permissions(&metadata));
    let kept = match side {
        None => Kept::Absent,
        Some(row) if row.mode == Mode::Symlink => Kept::Symlink {
            target: git::read(
                &repo.root,
                &["cat-file", "blob", row.oid.as_str()],
                deadline.reads(),
            )?,
        },
        Some(row) => Kept::File {
            bytes: git::read(
                &repo.root,
                &[
                    "cat-file",
                    "--filters",
                    &format!("--path={path}"),
                    row.oid.as_str(),
                ],
                deadline.reads(),
            )?,
            permissions: checkout_permissions(existing, row.mode),
        },
    };
    let resolved: Vec<IndexEntry> = side
        .into_iter()
        .map(|row| IndexEntry {
            stage: 0,
            ..row.clone()
        })
        .collect();
    index::put(&txn, &[(path, &resolved)])?;
    let after = index::read(&txn)?;
    let staged = IndexChange::differing(head, &before, &after)?;
    if staged.path_names().ne([path]) || index::at(&after, path) != resolved {
        return Err(files::changed(path));
    }
    let (applied, change, mut recorded) = store.record_with(repo, log, operation, |entry| {
        let copies = entry.files();
        store::private_folder()
            .create(&copies)
            .map_err(|error| files::failed(path, &error))?;
        files::unchanged(&repo.root, path, &seen.stat)?;
        let before = files::capture(&repo.root, path, &copies, "before".into())?;
        files::unchanged(&repo.root, path, &seen.stat)?;
        let after = match &kept {
            Kept::Absent => Content::Absent,
            Kept::Symlink { target } => Content::Symlink {
                target: target.clone(),
            },
            Kept::File { bytes, permissions } => {
                fs::write(copies.join("after"), bytes)
                    .map_err(|error| files::failed(path, &error))?;
                Content::File {
                    copy: "after".into(),
                    permissions: *permissions,
                }
            }
        };
        Ok(WholeChange {
            index: staged.clone(),
            scope: seen.scope.clone(),
            file: FileChange {
                path: path.into(),
                before,
                after,
            },
        })
    })?;
    recorded.durable()?;
    store.entry(applied.id).keep(&txn, &change.objects())?;
    let copies = store.entry(applied.id).files();
    let scratch = files::Scratch::new(&txn)?;
    let prepared = scratch.path().join("result");
    files::prepare(&change.file.after, &copies, &prepared)
        .map_err(|error| files::failed(path, &error))?;
    checkpoint("recorded", repo)?;
    if whole(repo, path, deadline.reads())?.version != *version {
        return Err(files::changed(path));
    }
    files::guard(&repo.root, &before, &[path], &RESOLVE)?;
    files::unchanged(&repo.root, path, &seen.stat)?;
    resolution::same_repository(repo, path, deadline.reads())?;
    files::place(&repo.root, applied.id, path, &change.file.after, &prepared)?;
    let placed = (|| {
        checkpoint("placed", repo)?;
        #[cfg(unix)]
        sync_parent(&repo.root, path)?;
        if !files::holds(&repo.root, path, &change.file.after, &copies)
            .map_err(|error| files::failed(path, &error))?
        {
            return Err(files::changed(path));
        }
        txn.publish(&super::Change::Whole(change.clone()))
    })();
    let published = recorded.pending_on_err(placed).map_err(recovery)?;
    recorded.confirm_checked().map_err(recovery)?;
    Ok((applied, Some(published)))
}

/// The nearest folder that still exists holds the new name or the removal.
#[cfg(unix)]
fn sync_parent(root: &std::path::Path, path: &str) -> Result<(), RepositoryError> {
    let mut folder = root.join(path);
    while folder.pop() && folder.starts_with(root) {
        if folder.is_dir() {
            return fs::File::open(&folder)
                .and_then(|folder| folder.sync_all())
                .map_err(|error| files::failed(path, &error));
        }
    }
    Ok(())
}

fn recovery(error: RepositoryError) -> RepositoryError {
    files::stopped(
        error,
        "The kept side was placed on disk and the conflict is still in the index. Refresh, then Undo puts the file back, or resolve it again.",
    )
}

pub(super) fn landed(
    repo: &Repo,
    entry: &EntryObjects,
    change: &WholeChange,
    deadline: WriteDeadline,
) -> Result<Option<WholeChange>, RepositoryError> {
    let path = &change.file.path;
    let rows = index::read_worktree(&repo.root, deadline.reads())?.0;
    files::guard(&repo.root, &rows, &[path], &RESOLVE)?;
    if scope(repo, path)? != change.scope {
        return Err(files::changed(path));
    }
    let at = |content| {
        files::holds(&repo.root, path, content, &entry.files())
            .map_err(|error| files::failed(path, &error))
    };
    if index::landed(repo, &change.index, deadline)? {
        return if at(&change.file.after)? {
            Ok(Some(change.clone()))
        } else {
            Err(files::changed(path))
        };
    }
    if at(&change.file.before)? {
        return Ok(None);
    }
    if at(&change.file.after)? {
        return Ok(Some(WholeChange {
            index: IndexChange::empty(change.index.head()),
            ..change.clone()
        }));
    }
    Err(files::changed(path))
}

pub(super) fn step(
    txn: &Txn<'_>,
    entry: &EntryObjects,
    change: &WholeChange,
    direction: Direction,
) -> Result<Restored, RepositoryError> {
    let repo = txn.repo();
    let path = &change.file.path;
    let expect = Expect {
        head: change.index.head(),
    };
    repo.head_as_seen(&expect, txn.deadline())?;
    if scope(repo, path)? != change.scope {
        return Err(files::changed(path));
    }
    let rows = index::read(txn)?;
    let copies = entry.files();
    let pending = files::check_files(
        &repo.root,
        &rows,
        &copies,
        std::slice::from_ref(&change.file),
        direction,
        &RESOLVE,
    )?;
    let restored = index::restore(txn, entry, &change.index, direction)?;
    files::place_checked(
        txn,
        entry.id(),
        &copies,
        &pending,
        direction,
        &files::STASH_WORDS,
        |_| {
            resolution::same_repository(repo, path, txn.deadline().reads())?;
            repo.head_as_seen(&expect, txn.deadline())?;
            if scope(repo, path)? != change.scope {
                return Err(files::changed(path));
            }
            Ok(())
        },
    )?;
    checkpoint("stepped", repo)?;
    Ok(
        if pending.is_empty() && restored == Restored::AlreadyThere {
            Restored::AlreadyThere
        } else {
            Restored::Staged
        },
    )
}

#[cfg(not(test))]
fn checkpoint(_point: &str, _repo: &Repo) -> Result<(), RepositoryError> {
    Ok(())
}

#[cfg(test)]
fn checkpoint(point: &str, repo: &Repo) -> Result<(), RepositoryError> {
    if repo.root.join(format!(".fail-whole-{point}")).exists() {
        Err(RepositoryError::new(
            crate::ErrorKind::GitFailed,
            format!("Injected {point} failure"),
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
