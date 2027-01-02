#![deny(
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]

mod branches;
mod change;
mod checkout;
mod commit;
mod conflicts;
mod discard;
mod files;
mod flush;
mod index;
mod merge;
mod partial;
mod pull_request;
mod rebase;
mod refresh;
mod refs;
mod replay;
mod repo;
mod resolution;
mod stash;
mod store;
mod tags;
mod txn;
mod worktrees;

use crate::{
    BranchRef, Coordinator, Head, Oid, RepositoryError, StagedStamp, StatusEntry,
    git::{LocalWrite, WriteDeadline},
};
pub(crate) use branches::merged_within;
pub use branches::{BranchTip, Start};
use change::{Change, Direction, Restored};
pub(crate) use conflicts::{conflict_summary_within, whole_file_within};
pub(crate) use merge::operation_within;
pub use merge::{
    MergeAction, MergeAttention, MergeContext, MergeOutcome, MergePlan, MergePrediction,
    MergeReport, MergeReview, MergeSelection, MergeSession, MergeSource, MergeState, MergeTracking,
    OperationProbe,
};
use partial::{Action, Part, Picks};
pub use partial::{LinePick, LineSide};
pub use pull_request::{
    Changes, CheckedOut, HeadFrom, NoPush, Plan, PullCheckout, PullHead, PullKey, Pushes, Relation,
};
pub use rebase::{RebaseOf, RebaseOnto, RebaseProgress, RebaseReview};
pub use replay::{ReplayKind, ReplayOf, ReplayPrediction, ReplayProgress, ReplayReview};
use repo::Repo;
pub(crate) use resolution::conflict_file_within;
use serde::{Deserialize, Serialize};
pub use stash::StashTip;
use std::{
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};
use store::{LockedStore, Log, Position};
pub use tags::TagTip;
pub(crate) use txn::{
    CommitTxn, MergeIndexTxn, MergeTxn, Outside, Published, RebaseTxn, RefTxn, ReplayTxn,
    ScratchIndex, Txn,
};
pub use worktrees::{NewWorktree, WorktreeBranch, WorktreeReview, WorktreeSource};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Operation {
    /// Stages what is on disk at each entry's paths, as `git add` does. The
    /// entries are `worktreeStatus` entries, sent back unchanged. An unmerged
    /// path is marked resolved.
    StageFiles { entries: Vec<StatusEntry> },
    SaveConflict {
        path: String,
        version: crate::ConflictVersion,
        #[serde(skip_serializing, default)]
        text: Option<String>,
    },
    /// Resolves a conflict with no lines to merge by keeping one side whole:
    /// writes that side's file, or removes the file when that side has none,
    /// and stages the result. `version` is what `conflictSummary` showed. Undo
    /// puts the conflict's stage rows and the file on disk back.
    ResolveWhole {
        path: String,
        version: crate::ConflictVersion,
        keep: crate::ConflictKeep,
    },
    /// Puts each entry's paths back to HEAD's version in the index, or
    /// removes them before the first commit. Unmerged paths are refused.
    UnstageFiles { entries: Vec<StatusEntry> },
    /// Commits the staged files with `message`, as `git commit` does, so
    /// hooks, signing, and message cleanup follow the user's config. `staged`
    /// is the `stagedStamp` of the status the user saw.
    Commit {
        message: String,
        staged: StagedStamp,
    },
    /// Replaces HEAD's commit with one that holds the staged files and
    /// `message`, keeping its parents and author.
    Amend {
        message: String,
        staged: StagedStamp,
    },
    /// Replaces HEAD's commit with one that has `message` and the same files,
    /// parents, and author. Staged files stay staged.
    EditMessage { message: String },
    /// Puts each entry's unstaged side back to the index's version on disk,
    /// and deletes each untracked file. The entries are `worktreeStatus`
    /// entries, sent back unchanged.
    Discard { entries: Vec<StatusEntry> },
    /// Stages every change of one hunk of `path`'s unstaged patch, as
    /// `git add -p` does with one `y`. `hunk` counts from 0. `shown` is the
    /// unstaged `worktreePatch` text the user saw.
    StageHunk {
        path: String,
        hunk: u32,
        shown: String,
    },
    /// Takes one hunk of `path`'s staged patch back out of the index.
    /// `shown` is the staged `worktreePatch` text.
    UnstageHunk {
        path: String,
        hunk: u32,
        shown: String,
    },
    /// As `StageHunk`, for the chosen lines. A line of context is ignored.
    StageLines {
        path: String,
        lines: Vec<LinePick>,
        shown: String,
    },
    /// As `UnstageHunk`, for the chosen lines.
    UnstageLines {
        path: String,
        lines: Vec<LinePick>,
        shown: String,
    },
    /// Puts one hunk of `path`'s unstaged patch back to the index's version
    /// on disk, or for an untracked file takes its lines out, deleting the
    /// file when none are left. `shown` is the unstaged `worktreePatch` text.
    DiscardHunk {
        path: String,
        hunk: u32,
        shown: String,
    },
    /// As `DiscardHunk`, for the chosen lines.
    DiscardLines {
        path: String,
        lines: Vec<LinePick>,
        shown: String,
    },
    /// Creates the local branch `name` at `at`, and when `at` is a
    /// remote-tracking branch sets it as the upstream, as `git branch` does.
    CreateBranch { name: String, at: Start },
    /// Renames a local branch with `git branch -m`, which moves its config
    /// and every worktree's HEAD that names it.
    RenameBranch { branch: BranchTip, to: String },
    /// Deletes a local branch no worktree uses, and its `branch.<name>.*`
    /// config.
    DeleteBranch { branch: BranchTip },
    /// Checks out a local branch, a remote-tracking branch, or a commit with
    /// `git switch`. A remote-tracking branch checks out the local branch its
    /// fetch refspec maps it to, or creates that branch tracking it.
    Checkout { target: Start },
    /// Creates the tag `name` at the commit `at`. With a message the tag is
    /// annotated, made by `git tag`, which signs it when `tag.gpgSign` or
    /// `tag.forceSignAnnotated` asks.
    CreateTag {
        name: String,
        at: Oid,
        message: Option<String>,
    },
    /// Undo puts the ref back at the same object.
    DeleteTag { tag: TagTip },
    /// Saves worktree changes with `git stash push`. An empty `paths` list
    /// saves every change. An empty `message` leaves Git's "WIP on ..." text.
    /// Undo puts the captured bytes and index rows back, then drops this stash
    /// commit. Redo stores that same commit again.
    StashPush {
        message: String,
        untracked: bool,
        paths: Vec<String>,
    },
    /// Applies `stash` with `git stash apply --index`. The entry stays in the
    /// list, and undo refuses unless it is still listed.
    StashApply { stash: StashTip },
    /// Applies `stash` and, when that is clean, drops it. A conflict keeps
    /// the entry.
    StashPop { stash: StashTip },
    /// Drops `stash`. Undo stores that same commit at `stash@{0}`.
    StashDrop { stash: StashTip },
    /// Applies a reviewed commit with `git cherry-pick` or `git revert`, with the
    /// user's hooks and signing. A clean result is a commit and an undo entry.
    /// Anything else answers `replayStopped` with no entry, and `mergeState` then
    /// reads `replay`.
    Replay { review: ReplayReview },
    /// Commits the cherry-pick or revert that Git holds in progress, with the
    /// user's hooks and signing. `staged` and `tree` are what `mergeState` showed.
    FinishReplay {
        of: ReplayOf,
        staged: StagedStamp,
        tree: Oid,
        message: String,
    },
    /// Rebases the checked-out `branch` onto the commit `onto` names, its
    /// upstream or a reviewed branch, with Git's merge backend, the user's hooks,
    /// and signing. A clean worktree is required. A rebase that stops where L1 Git can continue
    /// it answers `rebaseStopped` with no entry, and `mergeState` then reads
    /// `rebase`. Any other stop is aborted, so nothing changes. Undo puts the old
    /// tip back.
    Rebase {
        branch: BranchRef,
        #[serde(deserialize_with = "rebase::onto")]
        onto: RebaseOnto,
    },
    /// Commits the resolved step of the rebase Git holds in progress and goes on,
    /// with `git rebase --continue`, the user's hooks, and signing. The step keeps
    /// its message. `staged` and `tree` are what `mergeState` showed. A rebase this
    /// ends has one undo entry, which puts the branch back where the rebase began.
    /// A stop on the next step answers `rebaseStopped` with no entry.
    ContinueRebase {
        of: RebaseOf,
        staged: StagedStamp,
        tree: Oid,
    },
    /// Drops the step whose staged result equals HEAD and goes on, with `git
    /// rebase --skip`. It ends as Continue does.
    SkipRebase { of: RebaseOf, staged: StagedStamp },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Expect {
    /// The worktree's HEAD as `worktreeStatus` reported it.
    pub head: Head,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub id: EntryId,
    /// The worktree the write changed. One history covers every worktree of
    /// a repository, so this can differ from the request's `path`.
    pub root: String,
    pub operation: Operation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoHistory {
    pub undo: Option<Applied>,
    pub redo: Option<Applied>,
}

/// 16 lowercase hex digits on the wire. A newer entry has a larger id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EntryId(u64);

impl EntryId {
    fn after(newest: Option<Self>) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
            });
        Self(newest.map_or(now, |newest| now.max(newest.0 + 1)))
    }
}

impl TryFrom<String> for EntryId {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if let Ok(id) = u64::from_str_radix(&value, 16)
            && Self(id).to_string() == value
        {
            return Ok(Self(id));
        }
        Err("Use an undo entry id that L1 Git gave.")
    }
}

impl From<EntryId> for String {
    fn from(value: EntryId) -> Self {
        value.to_string()
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

impl Operation {
    fn local_write(&self) -> LocalWrite {
        match self {
            Self::SaveConflict { .. } => LocalWrite::SaveConflict,
            Self::ResolveWhole { .. } => LocalWrite::ResolveWhole,
            Self::StageFiles { .. } => LocalWrite::StageFiles,
            Self::UnstageFiles { .. } => LocalWrite::UnstageFiles,
            Self::Commit { .. } => LocalWrite::Commit,
            Self::Amend { .. } => LocalWrite::Amend,
            Self::EditMessage { .. } => LocalWrite::EditMessage,
            Self::Discard { .. } => LocalWrite::Discard,
            Self::StageHunk { .. } | Self::StageLines { .. } => LocalWrite::StagePart,
            Self::UnstageHunk { .. } | Self::UnstageLines { .. } => LocalWrite::UnstagePart,
            Self::DiscardHunk { .. } | Self::DiscardLines { .. } => LocalWrite::DiscardPart,
            Self::CreateBranch { .. } => LocalWrite::CreateBranch,
            Self::RenameBranch { .. } => LocalWrite::RenameBranch,
            Self::DeleteBranch { .. } => LocalWrite::DeleteBranch,
            Self::Checkout { .. } => LocalWrite::Checkout,
            Self::CreateTag { .. } => LocalWrite::CreateTag,
            Self::DeleteTag { .. } => LocalWrite::DeleteTag,
            Self::StashPush { .. } => LocalWrite::StashPush,
            Self::StashApply { .. } => LocalWrite::StashApply,
            Self::StashPop { .. } => LocalWrite::StashPop,
            Self::StashDrop { .. } => LocalWrite::StashDrop,
            Self::Replay { .. } => LocalWrite::ReplayStart,
            Self::FinishReplay { .. } => LocalWrite::ReplayFinish,
            Self::Rebase { .. } => LocalWrite::Rebase,
            Self::ContinueRebase { .. } => LocalWrite::RebaseContinue,
            Self::SkipRebase { .. } => LocalWrite::RebaseSkip,
        }
    }

    fn write(
        &self,
        repo: &Repo,
        store: &LockedStore,
        log: &Log,
        deadline: WriteDeadline,
        expect: &Expect,
    ) -> Result<(Applied, Option<Published>), RepositoryError> {
        let index = |command, entries| {
            let (txn, change) = index::edit(repo, deadline, expect, command, entries)?;
            let (applied, published) = txn.commit_write(store, log, self, &change)?;
            Ok((applied, Some(published)))
        };
        let writing = Writing {
            repo,
            store,
            log,
            deadline,
            operation: self,
        };
        let unpublished =
            |written: Result<Applied, RepositoryError>| written.map(|applied| (applied, None));
        let commit = |kind, message| unpublished(commit::commit(&writing, expect, kind, message));
        let index_part = |action, path, picks, shown| {
            let part = Part::new(action, path, picks, shown)?;
            let (txn, change) = index::edit_part(repo, deadline, expect, &part)?;
            let (applied, published) = txn.commit_write(store, log, self, &change)?;
            Ok((applied, Some(published)))
        };
        let discard_part = |path, picks, shown| {
            let part = Part::new(Action::Discard, path, picks, shown)?;
            discard::discard_part(&writing, expect, &part)
        };
        match self {
            Self::SaveConflict {
                path,
                version,
                text,
            } => resolution::save(
                &writing,
                expect,
                path,
                version,
                text.as_deref()
                    .ok_or_else(|| files::unsupported("Save result needs result text.".into()))?,
            ),
            Self::ResolveWhole {
                path,
                version,
                keep,
            } => conflicts::resolve(&writing, expect, path, version, *keep),
            Self::StageFiles { entries } => index(index::Command::Stage, entries),
            Self::UnstageFiles { entries } => index(index::Command::Unstage, entries),
            Self::Commit { message, staged } => commit(commit::Kind::New(staged), message),
            Self::Amend { message, staged } => commit(commit::Kind::Amend(staged), message),
            Self::EditMessage { message } => commit(commit::Kind::EditMessage, message),
            Self::Discard { entries } => discard::discard(&writing, expect, entries),
            Self::StageHunk { path, hunk, shown } => {
                index_part(Action::Stage, path, Picks::Hunk(*hunk), shown)
            }
            Self::UnstageHunk { path, hunk, shown } => {
                index_part(Action::Unstage, path, Picks::Hunk(*hunk), shown)
            }
            Self::StageLines { path, lines, shown } => {
                index_part(Action::Stage, path, Picks::Lines(lines), shown)
            }
            Self::UnstageLines { path, lines, shown } => {
                index_part(Action::Unstage, path, Picks::Lines(lines), shown)
            }
            Self::DiscardHunk { path, hunk, shown } => {
                discard_part(path, Picks::Hunk(*hunk), shown)
            }
            Self::DiscardLines { path, lines, shown } => {
                discard_part(path, Picks::Lines(lines), shown)
            }
            Self::CreateBranch { name, at } => unpublished(branches::create(&writing, name, at)),
            Self::RenameBranch { branch: tip, to } => {
                unpublished(branches::rename(&writing, tip, to))
            }
            Self::DeleteBranch { branch: tip } => unpublished(branches::delete(&writing, tip)),
            Self::Checkout { target } => unpublished(checkout::checkout(&writing, expect, target)),
            Self::CreateTag { name, at, message } => {
                unpublished(tags::create(&writing, name, at, message.as_deref()))
            }
            Self::DeleteTag { tag } => unpublished(tags::delete(&writing, tag)),
            Self::StashPush {
                message,
                untracked,
                paths,
            } => stash::push(&writing, expect, message, *untracked, paths),
            Self::StashApply { stash } => stash::apply(&writing, expect, stash, false),
            Self::StashPop { stash } => stash::apply(&writing, expect, stash, true),
            Self::StashDrop { stash } => unpublished(stash::drop_stash(&writing, stash)),
            Self::Replay { review } => unpublished(replay::apply(&writing, expect, review)),
            Self::FinishReplay {
                of,
                staged,
                tree,
                message,
            } => unpublished(replay::finish(&writing, expect, of, staged, tree, message)),
            Self::Rebase { branch, onto } => {
                unpublished(rebase::apply(&writing, expect, branch, onto))
            }
            Self::ContinueRebase { of, staged, tree } => unpublished(rebase::proceed(
                &writing,
                expect,
                of,
                staged,
                Some(tree),
                rebase::Proceed::Continue,
            )),
            Self::SkipRebase { of, staged } => unpublished(rebase::proceed(
                &writing,
                expect,
                of,
                staged,
                None,
                rebase::Proceed::Skip,
            )),
        }
    }
}

fn entry_path(entry: &StatusEntry) -> &str {
    match entry {
        StatusEntry::Ordinary { path, .. }
        | StatusEntry::Renamed { path, .. }
        | StatusEntry::Unmerged { path, .. }
        | StatusEntry::Untracked { path } => path,
    }
}

struct Writing<'a> {
    repo: &'a Repo,
    store: &'a LockedStore,
    log: &'a Log,
    deadline: WriteDeadline,
    operation: &'a Operation,
}

impl Coordinator {
    pub fn write(
        &self,
        path: &str,
        operation: &Operation,
        expect: &Expect,
    ) -> Result<Applied, RepositoryError> {
        let (applied, published) = self.locked(
            path,
            operation.local_write(),
            |repo, store, log, deadline| {
                merge::admit(&repo, operation, deadline)?;
                operation.write(&repo, store, &log, deadline, expect)
            },
        )?;
        if let Some(published) = published {
            published.run_hook();
        }
        Ok(applied)
    }

    /// Undoes `id` if it is the next entry to undo. If it is the next entry
    /// to redo, it was already undone, so this answers it again and changes
    /// nothing. Any other id answers `staleView`.
    pub fn undo(&self, path: &str, id: EntryId) -> Result<Applied, RepositoryError> {
        self.step(path, id, Direction::Undo)
    }

    /// The mirror of `undo`.
    pub fn redo(&self, path: &str, id: EntryId) -> Result<Applied, RepositoryError> {
        self.step(path, id, Direction::Redo)
    }

    /// Reads the current worktree's history after reconciling its merge session.
    /// It waits for the write lock like a write, so no write changes the
    /// history meanwhile, but it is a read, so the watcher does not count it.
    pub fn undo_history(&self, path: &str) -> Result<UndoHistory, RepositoryError> {
        let deadline = self.write_deadline(LocalWrite::Undo);
        let repo = Repo::open(path, deadline.reads())?;
        let common_dir = repo.common_dir.clone();
        self.read_under_write_lock(&common_dir, || {
            let store = LockedStore::lock(self.undo_dir(), &common_dir, deadline.reads())?;
            settled(
                repo,
                &store,
                LocalWrite::Undo,
                deadline.renewed(),
                |_, store, log, _| {
                    let applied = |id: Option<EntryId>| id.map(|id| store.applied(id)).transpose();
                    Ok(UndoHistory {
                        undo: applied(log.next_undo())?,
                        redo: applied(log.next_redo())?,
                    })
                },
            )
        })
    }

    fn locked<T>(
        &self,
        path: &str,
        write: LocalWrite,
        work: impl FnOnce(Repo, &LockedStore, Log, WriteDeadline) -> Result<T, RepositoryError>,
    ) -> Result<T, RepositoryError> {
        self.with_store(path, write, |repo, store, deadline| {
            settled(repo, store, write, deadline, work)
        })
    }

    /// `locked` for a write that records no entry: it always hands over the
    /// repository's own history, never a merge session's, so it can drop
    /// entries from the history that holds them.
    fn unrecorded<T>(
        &self,
        path: &str,
        write: LocalWrite,
        work: impl FnOnce(Repo, &LockedStore, Log, WriteDeadline) -> Result<T, RepositoryError>,
    ) -> Result<T, RepositoryError> {
        self.with_store(path, write, |repo, store, deadline| {
            let log = store.settled_log(&repo, deadline)?;
            work(repo, store, log, deadline)
        })
    }

    /// The write mutex, then the cross-process undo-store lock.
    fn with_store<T>(
        &self,
        path: &str,
        write: LocalWrite,
        work: impl FnOnce(Repo, &LockedStore, WriteDeadline) -> Result<T, RepositoryError>,
    ) -> Result<T, RepositoryError> {
        let deadline = self.write_deadline(write);
        let repo = Repo::open(path, deadline.reads())?;
        let common_dir = repo.common_dir.clone();
        self.writing(&common_dir, || {
            let store = LockedStore::lock(self.undo_dir(), &common_dir, deadline.reads())?;
            work(repo, &store, deadline.renewed())
        })
    }

    fn step(
        &self,
        path: &str,
        id: EntryId,
        direction: Direction,
    ) -> Result<Applied, RepositoryError> {
        let (applied, published) =
            self.locked(path, direction.write(), |opened, store, log, deadline| {
                let (applied, change) = store.record_of(id)?;
                merge::admit_step(&opened, &applied, &change, deadline)?;
                let step = match log.position(id, direction) {
                    Position::Next(step) => step,
                    Position::AlreadyDone => return Ok((store.applied(id)?, None)),
                    Position::Elsewhere => return Err(store::history_changed()),
                };
                let deadline = change
                    .step_write(direction)
                    .map_or(deadline, |write| self.write_deadline(write));
                let repo = if applied.root == opened.root() || change.repository_wide() {
                    opened
                } else {
                    opened.worktree(&applied.root, deadline.reads())?
                };
                let published =
                    change.step(&repo, store, &store.entry(id), step, direction, deadline)?;
                Ok((applied, published))
            })?;
        if let Some(published) = published {
            published.run_hook();
        }
        Ok(applied)
    }
}

/// Hands `work` the settled history that `write` records into: a running
/// merge session's, or the repository's own. The write that ends an
/// operation records into the repository's own.
fn settled<T>(
    repo: Repo,
    store: &LockedStore,
    write: LocalWrite,
    deadline: WriteDeadline,
    work: impl FnOnce(Repo, &LockedStore, Log, WriteDeadline) -> Result<T, RepositoryError>,
) -> Result<T, RepositoryError> {
    if let Some(dir) = merge::journal(&repo, deadline)?
        && !matches!(
            write,
            LocalWrite::ReplayFinish | LocalWrite::RebaseContinue | LocalWrite::RebaseSkip
        )
    {
        let session = LockedStore::lock(&dir, &repo.common_dir, deadline.reads())?;
        let log = session.settled_log(&repo, deadline)?;
        work(repo, &session, log, deadline)
    } else {
        let log = store.settled_log(&repo, deadline)?;
        work(repo, store, log, deadline)
    }
}
