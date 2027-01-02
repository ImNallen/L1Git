use super::{
    Applied, Repo, branches, checkout, conflicts, discard, files, index, rebase, refs, replay,
    resolution, stash,
    store::{EntryObjects, LockedStore, Objects, Step},
    tags,
    txn::{Published, Txn},
};
use crate::{
    RepositoryError,
    git::{LocalWrite, WriteDeadline},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "domain", rename_all = "camelCase")]
pub(super) enum Change {
    Index(index::IndexChange),
    Resolution(resolution::ResolutionChange),
    Whole(conflicts::WholeChange),
    Ref(refs::RefChange),
    Discard(discard::DiscardChange),
    Branch(branches::BranchChange),
    Checkout(checkout::CheckoutChange),
    Tag(tags::TagChange),
    Stash(stash::StashChange),
    Replay(replay::ReplayChange),
    Rebase(rebase::RebaseChange),
}

impl From<resolution::ResolutionChange> for Change {
    fn from(change: resolution::ResolutionChange) -> Self {
        Self::Resolution(change)
    }
}

impl From<conflicts::WholeChange> for Change {
    fn from(change: conflicts::WholeChange) -> Self {
        Self::Whole(change)
    }
}

impl From<discard::DiscardChange> for Change {
    fn from(change: discard::DiscardChange) -> Self {
        Self::Discard(change)
    }
}

impl From<branches::BranchChange> for Change {
    fn from(change: branches::BranchChange) -> Self {
        Self::Branch(change)
    }
}

impl From<checkout::CheckoutChange> for Change {
    fn from(change: checkout::CheckoutChange) -> Self {
        Self::Checkout(change)
    }
}

impl From<tags::TagChange> for Change {
    fn from(change: tags::TagChange) -> Self {
        Self::Tag(change)
    }
}

impl From<stash::StashChange> for Change {
    fn from(change: stash::StashChange) -> Self {
        Self::Stash(change)
    }
}

impl From<rebase::RebaseChange> for Change {
    fn from(change: rebase::RebaseChange) -> Self {
        Self::Rebase(change)
    }
}

impl From<replay::ReplayChange> for Change {
    fn from(change: replay::ReplayChange) -> Self {
        Self::Replay(change)
    }
}

impl Change {
    pub(super) fn objects(&self) -> Objects {
        match self {
            Self::Index(change) => Objects::exact(change.objects()),
            Self::Ref(change) => change.objects(),
            Self::Rebase(change) => change.objects(),
            Self::Stash(change) => Objects::exact(change.objects()),
            Self::Whole(change) => change.objects(),
            Self::Resolution(_)
            | Self::Discard(_)
            | Self::Branch(_)
            | Self::Checkout(_)
            | Self::Tag(_)
            | Self::Replay(_) => Objects::default(),
        }
    }

    pub(super) fn step(
        &self,
        repo: &Repo,
        store: &LockedStore,
        entry: &EntryObjects,
        step: Step,
        direction: Direction,
        deadline: WriteDeadline,
    ) -> Result<Option<Published>, RepositoryError> {
        match self {
            Self::Index(change) => {
                let txn = Txn::begin(repo, deadline)?;
                index::restore(&txn, entry, change, direction)?.finish(txn, store, step, self)
            }
            Self::Resolution(change) => {
                let txn = Txn::begin(repo, deadline)?;
                resolution::step(&txn, entry, change, direction)?;
                Ok(Some(txn.commit_step(store, step, self)?))
            }
            Self::Whole(change) => {
                let txn = Txn::begin(repo, deadline)?;
                conflicts::step(&txn, entry, change, direction)?.finish(txn, store, step, self)
            }
            Self::Ref(change) => {
                refs::restore(repo, entry, change, direction, deadline)?;
                store.save(step.log())?;
                Ok(None)
            }
            Self::Discard(change) => {
                let mut txn = Txn::begin(repo, deadline)?;
                match direction {
                    Direction::Undo => {
                        discard::put_back(&txn, &index::read(&txn)?, entry, change)?;
                        store.save(step.log())?;
                        Ok(None)
                    }
                    Direction::Redo => {
                        discard::redo(&txn, store, entry, change, &step)?;
                        Ok(Some(txn.publish(self)?))
                    }
                }
            }
            Self::Branch(change) => {
                branches::step(repo, entry, change, direction, deadline)?;
                store.save(step.log())?;
                Ok(None)
            }
            Self::Tag(change) => {
                tags::step(repo, entry, change, direction, deadline)?;
                store.save(step.log())?;
                Ok(None)
            }
            Self::Checkout(change) => {
                let trouble = checkout::step(repo, entry, change, direction, deadline)?;
                store.save(step.log())?;
                trouble.map_or(Ok(None), Err)
            }
            Self::Stash(change) => {
                stash::step(repo, store, entry, change, step, direction, deadline)
            }
            Self::Replay(change) => {
                replay::step(repo, entry, change, direction, deadline)?;
                store.save(step.log())?;
                Ok(None)
            }
            Self::Rebase(change) => {
                rebase::step(repo, entry, change, direction, deadline)?;
                store.save(step.log())?;
                Ok(None)
            }
        }
    }

    pub(super) const fn step_write(&self, direction: Direction) -> Option<LocalWrite> {
        match (self, direction) {
            (Self::Checkout(_), Direction::Undo) => Some(LocalWrite::UndoCheckout),
            (Self::Checkout(_), Direction::Redo) => Some(LocalWrite::RedoCheckout),
            (Self::Stash(_), Direction::Undo) => Some(LocalWrite::UndoStash),
            (Self::Stash(_), Direction::Redo) => Some(LocalWrite::RedoStash),
            (Self::Replay(_), Direction::Undo) => Some(LocalWrite::UndoReplay),
            (Self::Replay(_), Direction::Redo) => Some(LocalWrite::RedoReplay),
            (Self::Rebase(_), Direction::Undo) => Some(LocalWrite::UndoRebase),
            (Self::Rebase(_), Direction::Redo) => Some(LocalWrite::RedoRebase),
            (
                Self::Resolution(_)
                | Self::Whole(_)
                | Self::Index(_)
                | Self::Ref(_)
                | Self::Discard(_)
                | Self::Branch(_)
                | Self::Tag(_),
                _,
            ) => None,
        }
    }

    pub(super) fn landed(
        &self,
        repo: &Repo,
        entry: &EntryObjects,
        deadline: WriteDeadline,
    ) -> Result<Option<Self>, RepositoryError> {
        match self {
            Self::Resolution(change) => {
                Ok(resolution::landed(repo, entry, change, deadline)?.then(|| self.clone()))
            }
            Self::Whole(change) => {
                Ok(conflicts::landed(repo, entry, change, deadline)?.map(Self::Whole))
            }
            Self::Index(change) => Ok(index::landed(repo, change, deadline)?.then(|| self.clone())),
            Self::Ref(_) | Self::Discard(_) => Ok(Some(self.clone())),
            Self::Branch(change) => Ok(branches::landed(repo, change, deadline)?.map(Self::Branch)),
            Self::Checkout(change) => {
                Ok(checkout::landed(repo, change, deadline)?.map(Self::Checkout))
            }
            Self::Tag(change) => Ok(tags::landed(repo, change, deadline)?.map(Self::Tag)),
            Self::Stash(change) => {
                Ok(stash::landed(repo, entry, change, deadline)?.map(Self::Stash))
            }
            Self::Replay(change) => Ok(replay::landed(repo, change, deadline)?.map(Self::Replay)),
            Self::Rebase(change) => Ok(rebase::landed(repo, change, deadline)?.map(Self::Rebase)),
        }
    }

    pub(super) const fn repository_wide(&self) -> bool {
        match self {
            Self::Branch(_) | Self::Tag(_) => true,
            Self::Stash(change) => change.repository_wide(),
            Self::Resolution(_)
            | Self::Whole(_)
            | Self::Index(_)
            | Self::Ref(_)
            | Self::Discard(_)
            | Self::Checkout(_)
            | Self::Replay(_)
            | Self::Rebase(_) => false,
        }
    }

    pub(super) const fn keeps_overwritten_files(&self) -> bool {
        match self {
            Self::Discard(_) => true,
            Self::Resolution(_)
            | Self::Whole(_)
            | Self::Index(_)
            | Self::Ref(_)
            | Self::Branch(_)
            | Self::Checkout(_)
            | Self::Tag(_)
            | Self::Stash(_)
            | Self::Replay(_)
            | Self::Rebase(_) => false,
        }
    }

    pub(super) fn remove_copies_beside(&self, applied: &Applied) {
        match self {
            Self::Resolution(change) => files::remove_copy_beside(applied, &change.file.path),
            Self::Whole(change) => files::remove_copy_beside(applied, &change.file.path),
            Self::Discard(change) => discard::remove_copies_beside(applied, change),
            Self::Index(_)
            | Self::Ref(_)
            | Self::Branch(_)
            | Self::Checkout(_)
            | Self::Tag(_)
            | Self::Stash(_)
            | Self::Replay(_)
            | Self::Rebase(_) => {}
        }
    }

    pub(super) fn touches_skip_worktree(&self) -> bool {
        match self {
            Self::Index(change) => change.touches_skip_worktree(),
            Self::Stash(change) => change.touches_skip_worktree(),
            Self::Resolution(_)
            | Self::Whole(_)
            | Self::Ref(_)
            | Self::Discard(_)
            | Self::Branch(_)
            | Self::Checkout(_)
            | Self::Tag(_)
            | Self::Replay(_)
            | Self::Rebase(_) => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Restored {
    AlreadyThere,
    Staged,
}

impl Restored {
    pub(super) fn finish(
        self,
        txn: Txn<'_>,
        store: &LockedStore,
        step: Step,
        change: &Change,
    ) -> Result<Option<Published>, RepositoryError> {
        match self {
            Self::AlreadyThere => {
                store.save(step.log())?;
                Ok(None)
            }
            Self::Staged => Ok(Some(txn.commit_step(store, step, change)?)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    Undo,
    Redo,
}

impl Direction {
    pub(super) const fn write(self) -> LocalWrite {
        match self {
            Self::Undo => LocalWrite::Undo,
            Self::Redo => LocalWrite::Redo,
        }
    }
}
