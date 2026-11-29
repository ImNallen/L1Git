use super::{
    Applied, Change, Direction, RefTxn, Repo, Writing,
    refs::{self, Move},
    store::EntryObjects,
    txn::Runner,
};
use crate::{
    BranchMerged, BranchRef, ErrorKind, Oid, RemoteRef, RepositoryError, StaleReason,
    UpstreamMerged,
    git::{self, Capped, Deadline, WriteDeadline, Wrote},
    repository::{self, WorktreeRecord},
    stderr, sync,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

mod upstream;

use upstream::Upstream;
pub(super) use upstream::fetched_into;

/// A local branch and the tip the user saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BranchTip {
    pub reference: BranchRef,
    pub oid: Oid,
}

/// Where a new branch starts. A branch start must still point at `oid`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Start {
    Commit { oid: Oid },
    Local { reference: BranchRef, oid: Oid },
    Remote { reference: RemoteRef, oid: Oid },
}

impl Start {
    const fn oid(&self) -> &Oid {
        match self {
            Self::Commit { oid } | Self::Local { oid, .. } | Self::Remote { oid, .. } => oid,
        }
    }

    fn reference(&self) -> Option<&str> {
        match self {
            Self::Commit { .. } => None,
            Self::Local { reference, .. } => Some(reference.as_str()),
            Self::Remote { reference, .. } => Some(reference.as_str()),
        }
    }

    fn name(&self) -> &str {
        self.reference().unwrap_or(self.oid().as_str())
    }

    fn verified(&self) -> Option<Move> {
        self.reference().map(|reference| Move {
            name: reference.to_owned(),
            old: Some(self.oid().clone()),
            new: Some(self.oid().clone()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Slot {
    branch: BranchRef,
    pub(super) tip: Option<Oid>,
    pub(super) config: Vec<Setting>,
    pub(super) heads: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Setting {
    pub(super) key: String,
    pub(super) value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BranchChange {
    before: Vec<Slot>,
    after: Option<Vec<Slot>>,
}

impl BranchChange {
    pub(super) fn references(&self) -> Vec<String> {
        self.before
            .iter()
            .chain(self.after.iter().flatten())
            .map(|slot| slot.branch.as_str().to_owned())
            .collect()
    }

    fn landed(before: &[Slot], after: Vec<Slot>) -> Option<Self> {
        Transition::between(before, &after).ok()?;
        Some(Self {
            before: before.to_vec(),
            after: Some(after),
        })
    }
}

fn guarded(slots: &[Slot]) -> Vec<(&BranchRef, &Option<Oid>, &[String])> {
    slots
        .iter()
        .map(|slot| (&slot.branch, &slot.tip, slot.heads.as_slice()))
        .collect()
}

enum Transition<'a> {
    Create(&'a Slot),
    Delete(&'a Slot),
    Rename(&'a BranchRef, &'a BranchRef),
}

impl<'a> Transition<'a> {
    fn between(from: &'a [Slot], to: &'a [Slot]) -> Result<Self, RepositoryError> {
        match (from, to) {
            ([old], [new]) if old.tip.is_none() && new.tip.is_some() => Ok(Self::Create(new)),
            ([old], [new]) if old.tip.is_some() && new.tip.is_none() => Ok(Self::Delete(old)),
            ([a, b], [c, d])
                if a.tip.is_some() && d.tip.is_some() && b.tip.is_none() && c.tip.is_none() =>
            {
                Ok(Self::Rename(&a.branch, &b.branch))
            }
            ([a, b], [c, d])
                if b.tip.is_some() && c.tip.is_some() && a.tip.is_none() && d.tip.is_none() =>
            {
                Ok(Self::Rename(&b.branch, &a.branch))
            }
            _ => Err(git::malformed()),
        }
    }
}

pub(super) struct Listing {
    branches: Vec<refs::Listed>,
    config: Vec<(String, String)>,
    worktrees: Vec<WorktreeRecord>,
}

impl Listing {
    pub(super) fn read(repo: &Repo, reads: Deadline) -> Result<Self, RepositoryError> {
        let branches = refs::listed(repo, "refs/heads/", reads)?;
        let config = config(repo, &["--local"], reads)?;
        let worktrees = repository::worktree_records(&repo.root, reads)?;
        Ok(Self {
            branches,
            config,
            worktrees,
        })
    }

    pub(super) fn worktrees(&self) -> &[WorktreeRecord] {
        &self.worktrees
    }

    fn listed(&self, branch: &BranchRef) -> Option<&refs::Listed> {
        self.branches
            .iter()
            .find(|listed| listed.reference == branch.as_str())
    }

    pub(super) fn slot(&self, branch: &BranchRef) -> Result<Slot, RepositoryError> {
        let tip = self.listed(branch).map(|listed| listed.oid.clone());
        let prefix = format!("branch.{}.", branch.name());
        Ok(Slot {
            branch: branch.clone(),
            tip,
            config: self
                .config
                .iter()
                .filter_map(|(key, value)| {
                    let key = key.strip_prefix(&prefix).filter(|key| !key.contains('.'))?;
                    Some(Setting {
                        key: key.to_owned(),
                        value: value.clone(),
                    })
                })
                .collect(),
            heads: self
                .worktrees
                .iter()
                .filter(|record| record.branch() == Some(branch.as_str()))
                .map(|record| record.listed.clone())
                .collect(),
        })
    }

    fn slots_like(&self, slots: &[Slot]) -> Result<Vec<Slot>, RepositoryError> {
        slots.iter().map(|slot| self.slot(&slot.branch)).collect()
    }

    pub(super) fn refuse_symbolic(&self, branch: &BranchRef) -> Result<(), RepositoryError> {
        match self.listed(branch) {
            Some(listed) if !listed.symref.is_empty() => Err(RepositoryError::new(
                ErrorKind::InvalidRef,
                format!(
                    "{} points at {}. L1 Git does not change symbolic branches.",
                    branch.name(),
                    listed.symref
                ),
            )),
            Some(_) | None => Ok(()),
        }
    }

    pub(super) fn refuse_clash(
        &self,
        repo: &Repo,
        target: &BranchRef,
        source: Option<&BranchRef>,
    ) -> Result<(), RepositoryError> {
        let others = self
            .branches
            .iter()
            .filter_map(|listed| listed.reference.strip_prefix("refs/heads/"));
        refuse_clash(
            "branch",
            others,
            target.name(),
            source.map(BranchRef::name),
            folds_case(repo, &self.config),
        )
    }

    pub(super) fn refuse_in_use(&self, repo: &Repo, slot: &Slot) -> Result<(), RepositoryError> {
        let name = slot.branch.name();
        if let Some(root) = slot.heads.first() {
            return Err(RepositoryError::new(
                ErrorKind::Conflict,
                format!(
                    "{name} is checked out in {root}, so L1 Git cannot delete it. Switch that worktree to another branch first."
                ),
            ));
        }
        if let Some(gitdir) = operation_on(repo, &slot.branch) {
            let root = if gitdir == repo.common_dir {
                self.worktrees.first().map(|record| record.listed.clone())
            } else {
                fs::read_to_string(gitdir.join("gitdir")).ok().map(|file| {
                    Path::new(file.trim_end())
                        .parent()
                        .map_or_else(String::new, |root| root.to_string_lossy().into_owned())
                })
            }
            .unwrap_or_default();
            return Err(RepositoryError::new(
                ErrorKind::Conflict,
                format!(
                    "Git is rebasing or bisecting {name} in {root}, so L1 Git cannot delete it. Finish or abort that with Git first."
                ),
            ));
        }
        Ok(())
    }
}

/// A loose ref is a file, so a disk that folds case folds each folder and
/// name of a ref. Git records that in `core.ignorecase`, which a repository
/// copied from another disk can get wrong, so a disk that finds `refs` as
/// `REFS` folds too. Reftable keeps names apart on any disk.
pub(super) fn folds_case(repo: &Repo, config: &[(String, String)]) -> bool {
    let set = |name: &str, wanted: &str| {
        config
            .iter()
            .any(|(key, value)| key == name && value.eq_ignore_ascii_case(wanted))
    };
    !set("extensions.refstorage", "reftable")
        && (set("core.ignorecase", "true") || repo.common_dir.join("REFS").exists())
}

pub(super) fn refuse_clash<'a>(
    noun: &str,
    siblings: impl Iterator<Item = &'a str>,
    name: &str,
    renaming_from: Option<&str>,
    folds: bool,
) -> Result<(), RepositoryError> {
    let same = |a: &str, b: &str| a == b || (folds && a.to_lowercase() == b.to_lowercase());
    let clash = |message: String| Err(RepositoryError::new(ErrorKind::InvalidRef, message));
    if let Some(source) = renaming_from.filter(|source| *source != name && same(source, name)) {
        return clash(format!(
            "This repository does not tell names apart by case, so Git cannot rename '{source}' to '{name}' in one step. Rename it to another name first, then to '{name}'."
        ));
    }
    let wanted: Vec<_> = name.split('/').collect();
    for other in siblings.filter(|other| renaming_from != Some(*other)) {
        let theirs: Vec<_> = other.split('/').collect();
        let shared = wanted
            .iter()
            .zip(&theirs)
            .take_while(|(a, b)| a == b)
            .count();
        let last = |parts: &[&str]| shared + 1 == parts.len();
        let message = match (wanted.get(shared), theirs.get(shared)) {
            (None, None) => format!("A {noun} named '{name}' already exists."),
            (Some(a), Some(b)) if !same(a, b) => continue,
            (Some(_), Some(_)) if last(&wanted) && last(&theirs) => format!(
                "A {noun} named '{other}' already exists, and this repository does not tell names apart by case."
            ),
            (Some(_), Some(_)) if !last(&wanted) && !last(&theirs) => format!(
                "A {noun} named '{other}' already exists, and this repository does not tell names apart by case. Write the folder as '{}'.",
                theirs[..=shared].join("/")
            ),
            _ => format!(
                "A {noun} named '{other}' already exists, so Git cannot also store '{name}'."
            ),
        };
        return clash(message);
    }
    Ok(())
}

fn operation_on(repo: &Repo, branch: &BranchRef) -> Option<PathBuf> {
    let mut gitdirs = vec![repo.common_dir.clone()];
    if let Ok(names) = fs::read_dir(repo.common_dir.join("worktrees")) {
        gitdirs.extend(names.flatten().map(|name| name.path()));
    }
    gitdirs.into_iter().find(|gitdir| {
        let read = |file: &str| fs::read_to_string(gitdir.join(file)).unwrap_or_default();
        read("rebase-merge/head-name").trim_end() == branch.as_str()
            || read("rebase-apply/head-name").trim_end() == branch.as_str()
            || read("rebase-merge/update-refs")
                .lines()
                .any(|line| line == branch.as_str())
            || read("BISECT_START").trim_end() == branch.name()
    })
}

pub(super) fn config(
    repo: &Repo,
    scope: &[&str],
    reads: Deadline,
) -> Result<Vec<(String, String)>, RepositoryError> {
    let mut args = vec!["config"];
    args.extend(scope);
    args.extend(["-z", "--list"]);
    Ok(git::read(&repo.root, &args, reads)?
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .map(|record| {
            let text = git::text(record);
            match text.split_once('\n') {
                Some((key, value)) => (key.to_owned(), value.to_owned()),
                // Git reads a config key with no value as true.
                None => (text, "true".to_owned()),
            }
        })
        .collect())
}

const NAME_OUTPUT_CAP: usize = 64 * 1024;

fn invalid_name(name: &str) -> RepositoryError {
    RepositoryError::new(
        ErrorKind::InvalidRef,
        format!("'{name}' is not a valid branch name."),
    )
}

pub(super) fn new_name(
    repo: &Repo,
    name: &str,
    reads: Deadline,
) -> Result<BranchRef, RepositoryError> {
    if name.contains('\0') || name.starts_with("refs/") {
        return Err(invalid_name(name));
    }
    let name: &str = &git::precomposed(&repo.root, name, reads)?;
    let ran = git::run_capped(
        &repo.root,
        &["check-ref-format", "--branch", name],
        NAME_OUTPUT_CAP,
        reads,
    )?;
    let printed = match &ran.stdout {
        Capped::Within(printed) => git::line(printed),
        Capped::Over(_) => return Err(git::malformed()),
    };
    if ran.code != Some(0) {
        let said = ran.stderr();
        let reason = said
            .lines()
            .next()
            .map(|line| line.strip_prefix("fatal: ").unwrap_or(line).to_owned())
            .filter(|line| !line.is_empty());
        return Err(match reason {
            Some(reason) => RepositoryError::new(ErrorKind::InvalidRef, format!("{reason}.")),
            None => invalid_name(name),
        });
    }
    if printed != name {
        return Err(invalid_name(name));
    }
    BranchRef::try_from(format!("refs/heads/{name}")).map_err(|_| invalid_name(name))
}

pub(super) fn moved(name: &str) -> RepositoryError {
    RepositoryError::stale(
        StaleReason::BranchChanged,
        format!(
            "{name} is no longer at the commit L1 Git showed, so nothing changed. Refresh and try again."
        ),
    )
}

pub(super) fn exists_again(branch: &BranchRef, doing: &str) -> RepositoryError {
    let name = branch.name();
    RepositoryError::stale(
        StaleReason::BranchChanged,
        format!(
            "A branch named {name} exists again, so L1 Git cannot {doing} without taking over a branch it may not have made. Delete or rename {name} first."
        ),
    )
}

fn as_branch_changed(error: RepositoryError) -> RepositoryError {
    let head_moved = ErrorKind::StaleView {
        reason: StaleReason::HeadMoved,
    };
    if error.kind == head_moved {
        RepositoryError::stale(StaleReason::BranchChanged, error.message)
    } else {
        error
    }
}

pub(super) fn create(
    writing: &Writing<'_>,
    name: &str,
    at: &Start,
) -> Result<Applied, RepositoryError> {
    let reads = writing.deadline.reads();
    let branch = new_name(writing.repo, name, reads)?;
    let name = branch.name();
    let listing = Listing::read(writing.repo, reads)?;
    listing.refuse_clash(writing.repo, &branch, None)?;
    let before = listing.slot(&branch)?;
    if let Some(root) = before.heads.first() {
        return Err(RepositoryError::new(
            ErrorKind::Conflict,
            format!(
                "The worktree at {root} waits for its first commit on {name}, so a new {name} would move it. Choose another name."
            ),
        ));
    }
    if let Some(start) = at.reference()
        && !sync::is_at(&writing.repo.root, start, at.oid(), reads)?
    {
        return Err(moved(short(start)));
    }
    let upstream = Upstream::of(writing.repo, name, at, reads)?;
    let reflog = format!("branch: Created from {}", at.name());
    record_around(writing, vec![before], None, |txn| {
        let mut moves = vec![Move {
            name: branch.as_str().to_owned(),
            old: None,
            new: Some(at.oid().clone()),
        }];
        moves.extend(at.verified());
        refs::transact(txn, &moves, &reflog, "branch").map_err(as_branch_changed)?;
        upstream
            .as_ref()
            .map_or(Ok(()), |upstream| upstream.set(txn, name))
    })
}

pub(super) fn short(reference: &str) -> &str {
    reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/remotes/"))
        .unwrap_or(reference)
}

pub(super) fn rename(
    writing: &Writing<'_>,
    tip: &BranchTip,
    to: &str,
) -> Result<Applied, RepositoryError> {
    let reads = writing.deadline.reads();
    let target = new_name(writing.repo, to, reads)?;
    new_name(writing.repo, tip.reference.name(), reads).map_err(|error| {
        RepositoryError::new(
            error.kind,
            format!(
                "L1 Git cannot rename {}, because Git would refuse to give the name back on Undo: {}",
                tip.reference.name(),
                error.message
            ),
        )
    })?;
    if target == tip.reference {
        return Err(RepositoryError::new(
            ErrorKind::UnchangedPath,
            format!("The branch is already named {to}."),
        ));
    }
    let listing = Listing::read(writing.repo, reads)?;
    listing.refuse_symbolic(&tip.reference)?;
    let source = listing.slot(&tip.reference)?;
    if source.tip.as_ref() != Some(&tip.oid) {
        return Err(moved(tip.reference.name()));
    }
    listing.refuse_clash(writing.repo, &target, Some(&tip.reference))?;
    let left = listing.slot(&target)?;
    if !left.config.is_empty() {
        return Err(RepositoryError::new(
            ErrorKind::InvalidRef,
            format!(
                "This repository's config still holds settings for a branch named {to}, which Git would merge into the renamed branch. Remove them with git config --remove-section branch.{to}, or choose another name."
            ),
        ));
    }
    if let Some(root) = left.heads.first() {
        return Err(RepositoryError::new(
            ErrorKind::Conflict,
            format!(
                "The worktree at {root} waits for its first commit on {to}, so renaming a branch to {to} would move it. Choose another name."
            ),
        ));
    }
    let names = [tip.reference.name(), target.name()];
    record_around(writing, vec![source, left], None, |txn| {
        run_rename(txn, names[0], names[1])
    })
}

fn run_rename(txn: &RefTxn<'_>, from: &str, to: &str) -> Result<(), RepositoryError> {
    finished(
        &txn.branch(&["-m", "--", from, to])
            .run(txn.runner().deadline())?,
        "rename the branch",
    )
}

fn finished(wrote: &Wrote, what: &str) -> Result<(), RepositoryError> {
    if wrote.code() == Some(0) {
        return Ok(());
    }
    let said = wrote.stderr();
    let kind = if said.contains(stderr::LOCK_HELD) {
        ErrorKind::LockHeld
    } else {
        ErrorKind::GitFailed
    };
    Err(RepositoryError::new(
        kind,
        format!(
            "Git could not {what}. Git said: {}",
            stderr::summarize(said)
        ),
    ))
}

pub(super) fn delete(writing: &Writing<'_>, tip: &BranchTip) -> Result<Applied, RepositoryError> {
    let listing = Listing::read(writing.repo, writing.deadline.reads())?;
    listing.refuse_symbolic(&tip.reference)?;
    let before = listing.slot(&tip.reference)?;
    if before.tip.as_ref() != Some(&tip.oid) {
        return Err(moved(tip.reference.name()));
    }
    listing.refuse_in_use(writing.repo, &before)?;
    let config = before.config.clone();
    record_around(writing, vec![before], Some(tip), |txn| {
        run_delete(txn, tip)?;
        set_config(txn, &tip.reference, &config, &[])
    })
}

pub(super) fn run_delete(txn: &RefTxn<'_>, tip: &BranchTip) -> Result<(), RepositoryError> {
    let delete = Move {
        name: tip.reference.as_str().to_owned(),
        old: Some(tip.oid.clone()),
        new: None,
    };
    refs::transact(txn, &[delete], "branch: Deleted by L1 Git", "branch").map_err(as_branch_changed)
}

fn record_around(
    writing: &Writing<'_>,
    before: Vec<Slot>,
    packed: Option<&BranchTip>,
    act: impl FnOnce(&RefTxn<'_>) -> Result<(), RepositoryError>,
) -> Result<Applied, RepositoryError> {
    let txn = RefTxn::begin(writing.repo, writing.deadline)?;
    let (applied, _, recorded) =
        writing
            .store
            .record_with(writing.repo, writing.log, writing.operation, |entry| {
                if let Some(tip) = packed {
                    entry.keep_branch(txn.runner(), &tip.oid, tip.reference.name())?;
                }
                Ok(BranchChange {
                    before: before.clone(),
                    after: None,
                })
            })?;
    let acted = act(&txn);
    let reread = Listing::read(writing.repo, writing.deadline.renewed().reads())
        .and_then(|listing| listing.slots_like(&before));
    let after = match reread {
        Ok(after) => after,
        Err(error) => {
            recorded.stay_pending();
            return Err(acted.err().unwrap_or(error));
        }
    };
    if after == before {
        return Err(acted.err().unwrap_or_else(|| {
            RepositoryError::new(ErrorKind::UnchangedPath, "Git changed nothing.")
        }));
    }
    let Some(change) = BranchChange::landed(&before, after) else {
        let names: Vec<_> = before.iter().map(|slot| slot.branch.name()).collect();
        return Err(RepositoryError::stale(
            StaleReason::BranchChanged,
            format!(
                "{} changed in a way L1 Git cannot undo, so this change has no Undo. Refresh to see the branches.",
                names.join(" and ")
            ),
        ));
    };
    recorded.settle(&Change::Branch(change));
    acted.map(|()| applied)
}

pub(super) fn set_config(
    txn: &RefTxn<'_>,
    branch: &BranchRef,
    now: &[Setting],
    wanted: &[Setting],
) -> Result<(), RepositoryError> {
    if now == wanted {
        return Ok(());
    }
    let runner = txn.runner();
    let deadline = runner.deadline();
    let section = format!("branch.{}", branch.name());
    let what = "change the branch's settings";
    if !now.is_empty() {
        finished(
            &runner
                .git(&["config", "--local", "--remove-section", "--", &section])
                .run(deadline)?,
            what,
        )?;
    }
    for setting in wanted {
        let key = format!("{section}.{}", setting.key);
        finished(
            &runner
                .git(&["config", "--local", "--add", "--", &key, &setting.value])
                .run(deadline)?,
            what,
        )?;
    }
    Ok(())
}

pub(super) fn step(
    repo: &Repo,
    entry: &EntryObjects,
    change: &BranchChange,
    direction: Direction,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    let after = change.after.as_deref().ok_or_else(git::malformed)?;
    let (from, to, step, reflog) = match direction {
        Direction::Undo => (after, change.before.as_slice(), "undo", "l1git undo"),
        Direction::Redo => (change.before.as_slice(), after, "redo", "l1git redo"),
    };
    let listing = Listing::read(repo, deadline.reads())?;
    let mut current = listing.slots_like(from)?;
    let txn = RefTxn::begin(repo, deadline)?;
    let transition = Transition::between(from, to)?;
    if let Transition::Create(slot) = transition
        && guarded(&current) != guarded(from)
    {
        return Err(exists_again(&slot.branch, &format!("{step} this change")));
    }
    if guarded(&current) != guarded(to) {
        if guarded(&current) != guarded(from) {
            let names: Vec<_> = from.iter().map(|slot| slot.branch.name()).collect();
            return Err(RepositoryError::stale(
                StaleReason::BranchChanged,
                format!(
                    "{} changed after this change, so L1 Git cannot {step} it exactly. Refresh.",
                    names.join(" or ")
                ),
            ));
        }
        match transition {
            Transition::Create(slot) => {
                let tip = slot.tip.as_ref().ok_or_else(git::malformed)?;
                entry.bring_back_tip(txn.runner(), tip, "branch")?;
                let create = Move {
                    name: slot.branch.as_str().to_owned(),
                    old: None,
                    new: Some(tip.clone()),
                };
                refs::transact(&txn, &[create], reflog, "branch").map_err(as_branch_changed)?;
            }
            Transition::Delete(slot) => {
                listing.refuse_symbolic(&slot.branch)?;
                listing.refuse_in_use(repo, slot)?;
                let tip = slot.tip.clone().ok_or_else(git::malformed)?;
                entry.keep_branch(txn.runner(), &tip, slot.branch.name())?;
                run_delete(
                    &txn,
                    &BranchTip {
                        reference: slot.branch.clone(),
                        oid: tip,
                    },
                )?;
            }
            Transition::Rename(old, new) => {
                listing.refuse_symbolic(old)?;
                run_rename(&txn, old.name(), new.name())?;
            }
        }
        current = Listing::read(repo, deadline.renewed().reads())?.slots_like(to)?;
    } else if let Transition::Delete(slot) = transition {
        let tip = slot.tip.as_ref().ok_or_else(git::malformed)?;
        entry.keep_branch(txn.runner(), tip, slot.branch.name())?;
    }
    for (now, wanted) in current.iter().zip(to) {
        set_config(&txn, &wanted.branch, &now.config, &wanted.config)?;
    }
    Ok(())
}

pub(super) fn landed(
    repo: &Repo,
    change: &BranchChange,
    deadline: WriteDeadline,
) -> Result<Option<BranchChange>, RepositoryError> {
    let now = Listing::read(repo, deadline.reads())?.slots_like(&change.before)?;
    Ok(BranchChange::landed(&change.before, now))
}

pub(crate) fn merged_within(
    path: &str,
    branch: &BranchTip,
    reads: Deadline,
) -> Result<BranchMerged, RepositoryError> {
    let root = repository::root(path, reads)?;
    let tip = branch.oid.as_str();
    let ancestor = |of: &str| -> Result<bool, RepositoryError> {
        let ran = git::run(&root, &["merge-base", "--is-ancestor", tip, of], reads)?;
        Ok(ran.status.code() == Some(0))
    };
    let listed = git::read(
        &root,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(upstream)",
            branch.reference.as_str(),
        ],
        reads,
    )?;
    let upstream = listed
        .split(|byte| *byte == b'\n')
        .find_map(|row| {
            let (reference, upstream) = row.split_at(row.iter().position(|byte| *byte == 0)?);
            (reference == branch.reference.as_str().as_bytes()).then(|| git::text(&upstream[1..]))
        })
        .filter(|upstream| !upstream.is_empty());
    let upstream = match upstream {
        Some(reference) if repository::peel_to_commit(&root, &reference, reads)?.is_some() => {
            Some(UpstreamMerged {
                merged: ancestor(&reference)?,
                reference,
            })
        }
        Some(_) | None => None,
    };
    Ok(BranchMerged {
        head: ancestor("HEAD")?,
        upstream,
    })
}

#[cfg(test)]
mod tests;
