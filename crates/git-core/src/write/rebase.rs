use super::{
    Applied, BranchTip, Change, Direction, Expect, MergePrediction, MergeSource, Operation,
    RebaseTxn, ReplayOf, Repo, Writing, commit, entry_path, merge,
    refs::{self, Files, RefChange},
    replay::{self, Paths, Picked, Resolution},
    store::{self, EntryObjects, Objects, Recorded},
    txn::Runner,
};
use crate::{
    BranchRef, ErrorKind, Head, Oid, RemoteRef, RepositoryError, StagedStamp, StaleReason,
    StatusEntry,
    git::{self, Deadline, WriteDeadline, Wrote},
    status::{self, Untracked},
    stderr,
    sync::{self, InProgress},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, path::PathBuf};

const STEPPING: &str = "This rebase";
/// How a sentence names it, as `replay::known_footprint` asks.
const NAME: &str = "the rebase";

/// The identity Continue, Skip, and Abort carry. Git's own state answers it again
/// on every request, so a rebase that moved on answers `staleView`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebaseOf {
    /// `rebase-merge/head-name`, the branch Git moves when the rebase ends.
    pub branch: BranchRef,
    pub onto: Oid,
    /// Where `branch` pointed before the rebase, which Abort puts back.
    pub orig_head: Oid,
    /// `REBASE_HEAD`, the commit Git stopped applying.
    pub step: Oid,
}

/// Derived on every read from `rebase-merge/` and the index. L1 Git stores none of
/// it as state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseProgress {
    pub root: String,
    pub branch: BranchRef,
    pub onto: Oid,
    /// A branch that points at `onto`, the rebased branch's upstream first, so the
    /// panel can name it. `None` when no local or remote-tracking branch does.
    pub onto_name: Option<String>,
    pub orig_head: Oid,
    pub step: Oid,
    pub subject: String,
    /// The step's place in the rebase, from `msgnum` and `end`.
    pub done: u32,
    pub total: u32,
    /// The detached HEAD: `onto` and the commits replayed so far.
    pub head: Head,
    pub footprint: Vec<String>,
    /// The paths `merge-tree` says conflict, which are the paths Git stopped on.
    /// They stay listed once resolved.
    pub conflicted: Vec<String>,
    pub unresolved: Vec<String>,
    pub staged: StagedStamp,
    /// `None` while a path is unmerged.
    pub tree: Option<Oid>,
    /// The staged result equals HEAD. Continue refuses, and Skip drops the commit.
    pub empty: bool,
}

impl RebaseProgress {
    #[must_use]
    pub fn of(&self) -> RebaseOf {
        RebaseOf {
            branch: self.branch.clone(),
            onto: self.onto.clone(),
            orig_head: self.orig_head.clone(),
            step: self.step.clone(),
        }
    }
}

impl RebaseOf {
    fn pick(&self) -> ReplayOf {
        ReplayOf::picking(self.step.clone())
    }

    /// Where the branch was, which a finished rebase's undo entry moves it back to.
    fn before(&self) -> Head {
        Head::Attached {
            reference: self.branch.as_str().to_owned(),
            oid: self.orig_head.as_str().to_owned(),
        }
    }
}

/// What a rebase replays the checked-out branch onto. The variant decides only what
/// makes the request stale and how a refusal names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RebaseOnto {
    /// Pull (Rebase). Refuses as stale unless `reference` is still the upstream.
    Upstream { reference: RemoteRef },
    /// A reviewed local or remote-tracking branch. Refuses as stale unless
    /// `reference` still points at `oid`, the commit the review showed.
    Branch { reference: String, oid: Oid },
}

/// Reads `Operation::Rebase`'s `onto`, which undo entries from before rebasing onto
/// a chosen branch hold as the bare upstream ref.
pub(super) fn onto<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<RebaseOnto, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Upstream(RemoteRef),
        Tagged(RebaseOnto),
    }
    Ok(match Wire::deserialize(deserializer)? {
        Wire::Upstream(reference) => RebaseOnto::Upstream { reference },
        Wire::Tagged(onto) => onto,
    })
}

impl RebaseOnto {
    /// How a refusal names the command.
    const fn who(&self) -> &'static str {
        match self {
            Self::Upstream { .. } => "Pull (Rebase)",
            Self::Branch { .. } => "Rebase",
        }
    }

    fn reference(&self) -> &str {
        match self {
            Self::Upstream { reference } => reference.as_str(),
            Self::Branch { reference, .. } => reference,
        }
    }

    /// The commit to replay onto, once the request still holds.
    fn target(
        &self,
        repo: &Repo,
        branch: &BranchRef,
        deadline: WriteDeadline,
    ) -> Result<Oid, RepositoryError> {
        match self {
            Self::Upstream { reference } => {
                let upstream = git::read(
                    &repo.root,
                    &["for-each-ref", "--format=%(upstream)", branch.as_str()],
                    deadline.reads(),
                )?;
                if git::line(&upstream) != reference.as_str() {
                    return Err(RepositoryError::stale(
                        StaleReason::BranchChanged,
                        format!(
                            "The upstream of {} changed since L1 Git read it, so nothing changed. Refresh and pull again.",
                            branch.name()
                        ),
                    ));
                }
                commit_of(repo, reference.as_str(), deadline)
            }
            Self::Branch { reference, oid } => {
                onto_branch(repo, branch, reference, deadline)?;
                if commit::resolve(repo, deadline, reference)?.as_ref() != Some(oid) {
                    return Err(RepositoryError::stale(
                        StaleReason::BranchChanged,
                        format!(
                            "{} moved since L1 Git showed the rebase, so nothing changed. Review it again.",
                            short(reference)
                        ),
                    ));
                }
                Ok(oid.clone())
            }
        }
    }
}

fn short(reference: &str) -> &str {
    reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/remotes/"))
        .unwrap_or(reference)
}

/// Refuses what a branch rebase cannot take: `branch` itself, or anything but an
/// exact local or remote-tracking branch.
fn onto_branch(
    repo: &Repo,
    branch: &BranchRef,
    reference: &str,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    if reference == branch.as_str() {
        return Err(merge::refused(format!(
            "Select a branch other than {} to rebase it onto.",
            branch.name()
        )));
    }
    if !merge::exact_branch(repo, reference, deadline)? {
        return Err(merge::refused(
            "Select an existing local or remote-tracking branch to rebase onto, by its full ref name.",
        ));
    }
    Ok(())
}

/// What rebasing the checked-out branch onto a selected branch would do. Refuses
/// what `apply` refuses before Git runs, except a worktree that is not clean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseReview {
    pub root: String,
    /// The checked-out branch and its tip.
    pub branch: BranchTip,
    pub onto: MergeSource,
    /// The commits Git replays: those in `onto..branch` that are not merges and
    /// whose change `onto` does not already hold.
    pub commits: u32,
    /// `None` when `merge-tree` cannot simulate a step.
    pub prediction: Option<MergePrediction>,
    /// The branch has an upstream whose tip the rebased branch leaves behind, so
    /// pushing it afterwards replaces commits on the remote.
    pub published: bool,
}

/// `change.json` exists from before Git runs, so a crash can never leave a
/// pending entry with no recorded change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum RebaseChange {
    Pending { before: Head, onto: Oid },
    Landed(RefChange),
}

impl RebaseChange {
    pub(super) fn objects(&self) -> Objects {
        match self {
            Self::Pending { .. } => Objects::default(),
            Self::Landed(change) => change.objects(),
        }
    }
}

/// Replays the commits of the checked-out `branch` onto what `onto` names, as
/// `git pull --rebase` or `git rebase <branch>` does. A rebase that stops where
/// L1 Git can continue it stays in progress and answers `rebaseStopped`, with no
/// entry: whichever Continue or Skip ends it records one. Any other stop is
/// aborted, so nothing changes.
pub(super) fn apply(
    writing: &Writing<'_>,
    expect: &Expect,
    branch: &BranchRef,
    onto: &RebaseOnto,
) -> Result<Applied, RepositoryError> {
    let &Writing {
        repo,
        store,
        log,
        deadline,
        operation,
    } = writing;
    if let Some(applied) = already_landed(writing, expect)? {
        return Ok(applied);
    }
    let head = repo.head_as_seen(expect, deadline)?;
    let before = match &head {
        Head::Attached { reference, .. } if reference == branch.as_str() => {
            refs::oid(&head).ok_or_else(git::malformed)?
        }
        Head::Attached { .. } | Head::Detached { .. } | Head::Unborn { .. } => {
            return Err(merge::refused(format!(
                "{} is not checked out in this worktree, so L1 Git did not rebase it.",
                branch.name()
            )));
        }
    };
    if let Some(running) = sync::in_progress(&repo.root, deadline.reads())?.first() {
        return Err(merge::refused(format!(
            "{} is in progress in this worktree. Finish or abort it before you {}.",
            refs::capitalized(running.name()),
            match onto {
                RebaseOnto::Upstream { .. } => "pull",
                RebaseOnto::Branch { .. } => "rebase",
            }
        )));
    }
    let who = onto.who();
    merge::safe_index_for(repo, who, deadline)?;
    let (entries, _) = status::entries(&repo.root, Untracked::No, deadline.reads())?;
    if !entries.is_empty() {
        return Err(merge::refused(format!(
            "Commit or stash these changes before you rebase: {}.",
            entries
                .iter()
                .map(entry_path)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let target = onto.target(repo, branch, deadline)?;
    if ancestor(repo, &target, &before, deadline)? {
        return Err(contained(branch, onto.reference()));
    }
    let collisions =
        written(repo, who, &before, &target, deadline)?.colliding(repo, who, deadline)?;
    if !collisions.is_empty() {
        return Err(merge::refused(format!(
            "Preserve these untracked or ignored files first, because the rebase would write to their paths: {}.",
            collisions.join(", ")
        )));
    }
    let (applied, _, mut recorded) = store.record_with(repo, log, operation, |_| {
        Ok(RebaseChange::Pending {
            before: head.clone(),
            onto: target.clone(),
        })
    })?;
    recorded.durable()?;
    let txn = RebaseTxn::begin(repo, deadline)?;
    let wrote = recorded.pending_on_err(txn.rebase(&target).run(deadline))?;
    let txn = txn.renewed();
    match wrote.code() {
        Some(0) => {
            land(recorded, txn.runner(), &head, &target)?;
            Ok(applied)
        }
        Some(_) => Err(stopped(repo, &txn, &head, &wrote, onto).unwrap_or_else(|error| error)),
        // A killed Git may have finished. The next request settles from Git's state.
        None => {
            recorded.stay_pending();
            Err(stopped(repo, &txn, &head, &wrote, onto).unwrap_or_else(|error| error))
        }
    }
}

fn contained(branch: &BranchRef, onto: &str) -> RepositoryError {
    RepositoryError::new(
        ErrorKind::UnchangedPath,
        format!(
            "{} already contains {}, so there is nothing to rebase.",
            branch.name(),
            short(onto)
        ),
    )
}

/// Reads what rebasing the checked-out branch onto `reference` would do. Changes
/// nothing but `merge-tree`'s loose objects.
pub(super) fn review(
    repo: &Repo,
    reference: &str,
    deadline: WriteDeadline,
) -> Result<RebaseReview, RepositoryError> {
    let Head::Attached {
        reference: head,
        oid,
    } = repo.head(deadline)?
    else {
        return Err(merge::refused(
            "Rebase needs a checked-out local branch with an existing commit.",
        ));
    };
    let branch = BranchRef::try_from(head).map_err(|_| git::malformed())?;
    let before = Oid::try_from(oid).map_err(|_| git::malformed())?;
    onto_branch(repo, &branch, reference, deadline)?;
    let target = commit_of(repo, reference, deadline)?;
    if ancestor(repo, &target, &before, deadline)? {
        return Err(contained(&branch, reference));
    }
    let picks = oids(
        repo,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            "--no-merges",
            "--cherry-pick",
            "--right-only",
            &format!("{}...{}", target.as_str(), before.as_str()),
        ],
        deadline,
    )?;
    let prediction = ahead(repo, "Rebase", &target, &picks, deadline)?
        .conflicts
        .map(|paths| {
            if paths.is_empty() {
                MergePrediction::Clean
            } else {
                MergePrediction::Conflict {
                    paths: paths.into_iter().collect(),
                }
            }
        });
    Ok(RebaseReview {
        root: repo.root(),
        published: left_behind(repo, &branch, &target, deadline)?,
        branch: BranchTip {
            reference: branch,
            oid: before,
        },
        onto: MergeSource {
            reference: reference.to_owned(),
            oid: target,
        },
        commits: u32::try_from(picks.len()).unwrap_or(u32::MAX),
        prediction,
    })
}

/// `branch` has an upstream whose tip is not in `onto`, so the rebased branch,
/// which is `onto` and new commits, no longer reaches it.
fn left_behind(
    repo: &Repo,
    branch: &BranchRef,
    onto: &Oid,
    deadline: WriteDeadline,
) -> Result<bool, RepositoryError> {
    let upstream = git::line(&git::read(
        &repo.root,
        &["for-each-ref", "--format=%(upstream)", branch.as_str()],
        deadline.reads(),
    )?);
    if upstream.is_empty() {
        return Ok(false);
    }
    match commit::resolve(repo, deadline, &upstream)? {
        Some(tip) => Ok(!ancestor(repo, &tip, onto, deadline)?),
        None => Ok(false),
    }
}

fn commit_of(repo: &Repo, name: &str, deadline: WriteDeadline) -> Result<Oid, RepositoryError> {
    let output = git::read(
        &repo.root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{name}^{{commit}}"),
        ],
        deadline.reads(),
    )?;
    Oid::try_from(git::line(&output))
}

/// Every path a rebase may write: Git checks out `onto`, then picks each local
/// commit onto it.
fn written(
    repo: &Repo,
    who: &str,
    before: &Oid,
    onto: &Oid,
    deadline: WriteDeadline,
) -> Result<Ahead, RepositoryError> {
    let picks = oids(
        repo,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            "--no-merges",
            &format!("{}..{}", onto.as_str(), before.as_str()),
        ],
        deadline,
    )?;
    let mut ahead = ahead(repo, who, onto, &picks, deadline)?;
    ahead.paths.extend(merge::names(
        repo,
        who,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            before.as_str(),
            onto.as_str(),
        ],
        deadline,
    )?);
    Ok(ahead)
}

fn oids(repo: &Repo, args: &[&str], deadline: WriteDeadline) -> Result<Vec<Oid>, RepositoryError> {
    git::text(&git::read(&repo.root, args, deadline.reads())?)
        .lines()
        .map(|line| Oid::try_from(line.to_owned()))
        .collect()
}

/// What the rest of a rebase may write. `git rebase` overwrites an ignored file
/// there, silently.
#[derive(Default)]
struct Ahead {
    paths: Vec<String>,
    /// For a step `merge-tree` cannot simulate: a path ending in one of these, in
    /// whichever directory a directory rename moves it to.
    tails: Vec<String>,
    /// The paths any step stops on, or `None` once a step cannot be simulated.
    conflicts: Option<BTreeSet<String>>,
}

impl Ahead {
    fn colliding(
        &self,
        repo: &Repo,
        who: &str,
        deadline: WriteDeadline,
    ) -> Result<Vec<String>, RepositoryError> {
        merge::colliding(repo, who, &self.paths, &self.tails, deadline)
    }
}

/// The single answer to what the rest of a rebase writes once the worktree holds
/// `from`, a commit or a tree, and Git picks each of `picks` in turn. Rename
/// detection, directory renames included, can write a commit's change where the
/// commit names no path, so each pick is simulated onto the tree the one before it
/// left, as Git would merge it. A conflicted tree carries on the chain: Git stops
/// there and the next Continue checks again, so the later steps count only to be
/// safe. Once a step cannot be simulated, as in a partial clone that lacks a blob,
/// that step and every later one count as `unsimulated` says.
fn ahead(
    repo: &Repo,
    who: &str,
    from: &Oid,
    picks: &[Oid],
    deadline: WriteDeadline,
) -> Result<Ahead, RepositoryError> {
    let mut ahead = Ahead {
        conflicts: Some(BTreeSet::new()),
        ..Ahead::default()
    };
    let (mut head, mut simulating) = (from.clone(), true);
    for commit in picks {
        if simulating {
            if let Some(Picked {
                tree,
                written,
                conflicted,
            }) = replay::pick_onto(repo, commit, &head, deadline)?
            {
                ahead.paths.extend(written);
                if let Some(conflicts) = &mut ahead.conflicts {
                    conflicts.extend(conflicted);
                }
                head = tree;
                continue;
            }
            simulating = false;
            ahead.conflicts = None;
        }
        unsimulated(repo, who, commit, &head, &mut ahead, deadline)?;
    }
    Ok(ahead)
}

/// A step L1 Git cannot simulate writes the paths the commit changes. A directory
/// rename on either side moves a path the other side adds out of a directory this
/// side removed, keeping the part below it, into a directory L1 Git cannot name.
/// So that part counts as a tail. `onto`, the last tree simulated, stands in for
/// the one the step merges onto.
fn unsimulated(
    repo: &Repo,
    who: &str,
    commit: &Oid,
    onto: &Oid,
    ahead: &mut Ahead,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    let (parent, _) = ReplayOf::picking(commit.clone()).sides(repo, deadline)?;
    let theirs = changes(repo, who, &parent, commit.as_str(), deadline)?;
    let ours = changes(repo, who, &parent, onto.as_str(), deadline)?;
    ahead.tails.extend(moved(
        &theirs,
        &removed(repo, who, &ours, onto.as_str(), deadline)?,
    ));
    ahead.tails.extend(moved(
        &ours,
        &removed(repo, who, &theirs, commit.as_str(), deadline)?,
    ));
    ahead.paths.extend(theirs.into_iter().map(|(_, path)| path));
    Ok(())
}

/// `(status, path)` for each path that differs between two trees.
fn changes(
    repo: &Repo,
    who: &str,
    from: &str,
    to: &str,
    deadline: WriteDeadline,
) -> Result<Vec<(String, String)>, RepositoryError> {
    let listed = merge::names(
        repo,
        who,
        &[
            "diff-tree",
            "-r",
            "--no-renames",
            "--name-status",
            "-z",
            from,
            to,
        ],
        deadline,
    )?;
    Ok(listed
        .chunks_exact(2)
        .map(|pair| (pair[0].clone(), pair[1].clone()))
        .collect())
}

/// The directories that held a path `changes` deletes and that `tree` no longer has,
/// which are the only ones Git can detect as renamed.
fn removed(
    repo: &Repo,
    who: &str,
    changes: &[(String, String)],
    tree: &str,
    deadline: WriteDeadline,
) -> Result<BTreeSet<String>, RepositoryError> {
    let holding: BTreeSet<_> = changes
        .iter()
        .filter(|(status, _)| status == "D")
        .flat_map(|(_, path)| directories(path).map(str::to_owned))
        .collect();
    if holding.is_empty() {
        return Ok(holding);
    }
    let present: BTreeSet<_> = merge::names(
        repo,
        who,
        &["ls-tree", "-r", "-d", "--name-only", "-z", tree],
        deadline,
    )?
    .into_iter()
    .collect();
    Ok(holding
        .into_iter()
        .filter(|directory| !present.contains(directory))
        .collect())
}

/// The part below each removed directory of every path `changes` writes.
fn moved(changes: &[(String, String)], removed: &BTreeSet<String>) -> Vec<String> {
    changes
        .iter()
        .filter(|(status, _)| status != "D")
        .flat_map(|(_, path)| {
            directories(path)
                .filter(|directory| removed.contains(*directory))
                .map(|directory| path[directory.len() + 1..].to_owned())
        })
        .collect()
}

fn directories(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(at, _)| &path[..at])
}

fn ancestor(
    repo: &Repo,
    ancestor: &Oid,
    of: &Oid,
    deadline: WriteDeadline,
) -> Result<bool, RepositoryError> {
    let ran = git::run(
        &repo.root,
        &[
            "merge-base",
            "--is-ancestor",
            ancestor.as_str(),
            of.as_str(),
        ],
        deadline.reads(),
    )?;
    match ran.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(git::read_failed()),
    }
}

fn rebasing(repo: &Repo, deadline: WriteDeadline) -> Result<bool, RepositoryError> {
    Ok(sync::in_progress(&repo.root, deadline.reads())?
        .iter()
        .any(|running| matches!(running, InProgress::Rebase | InProgress::RebaseOrAm)))
}

/// Git exited without finishing. It either refused before it started, as a
/// `pre-rebase` hook can, or it stopped partway. A stop L1 Git can continue stays,
/// and this aborts any other.
fn stopped(
    repo: &Repo,
    txn: &RebaseTxn<'_>,
    head: &Head,
    wrote: &Wrote,
    onto: &RebaseOnto,
) -> Result<RepositoryError, RepositoryError> {
    let deadline = txn.runner().deadline();
    let said = stderr::summarize(wrote.stderr());
    if !rebasing(repo, deadline)? {
        return Ok(RepositoryError::new(
            ErrorKind::GitFailed,
            if repo.head(deadline)? == *head {
                format!("Git did not rebase, and nothing changed. Git said: {said}")
            } else {
                format!(
                    "Git stopped the rebase, but HEAD moved anyway. Check the history. Git said: {said}"
                )
            },
        ));
    }
    if let Some(progress) = progress(repo, deadline)? {
        return Ok(stopped_on(&progress, wrote.stderr()));
    }
    let (entries, _) = status::entries(&repo.root, Untracked::No, deadline.reads())?;
    let conflicts = merge::unresolved(&entries);
    let aborted = txn.abort().run(deadline)?;
    if aborted.code() != Some(0) || rebasing(repo, deadline)? || repo.head(deadline)? != *head {
        return Ok(RepositoryError::new(
            ErrorKind::Conflict,
            format!(
                "The rebase stopped, and L1 Git could not abort it. Finish or abort it with Git. Git said: {}",
                stderr::summarize(aborted.stderr())
            ),
        ));
    }
    Ok(if conflicts.is_empty() {
        RepositoryError::new(
            ErrorKind::GitFailed,
            format!(
                "The rebase stopped, so L1 Git aborted it and nothing changed. Git said: {said}"
            ),
        )
    } else {
        RepositoryError::new(
            ErrorKind::Conflict,
            format!(
                "The rebase stopped on conflicts in {}, so L1 Git aborted it and nothing changed. {}",
                conflicts.join(", "),
                match onto {
                    RebaseOnto::Upstream { .. } =>
                        "Use Pull (Fast-forward if possible) to merge instead.".to_owned(),
                    RebaseOnto::Branch { reference, .. } =>
                        format!("Merge {} instead.", short(reference)),
                }
            ),
        )
    })
}

fn unexpected() -> RepositoryError {
    RepositoryError::new(
        ErrorKind::GitFailed,
        "Git stopped the rebase, but HEAD is not where L1 Git expected, so it has no undo entry for it. Check the history.",
    )
}

fn land(
    recorded: Recorded<'_>,
    runner: &impl Runner,
    before: &Head,
    onto: &Oid,
) -> Result<(), RepositoryError> {
    let deadline = runner.deadline();
    let after = runner.repo().head(deadline)?;
    let change =
        landed_change(runner.repo(), before, onto, &after, deadline)?.ok_or_else(unexpected)?;
    recorded
        .complete(runner, &Change::Rebase(change))
        .map_err(|error| {
            RepositoryError::new(
                error.kind,
                format!(
                    "Git finished the rebase, but L1 Git could not record it, so it cannot undo it. {}",
                    error.message
                ),
            )
        })
}

/// The old tip stays kept, because the rebased branch no longer reaches it.
fn landed_change(
    repo: &Repo,
    before: &Head,
    onto: &Oid,
    after: &Head,
    deadline: WriteDeadline,
) -> Result<Option<RebaseChange>, RepositoryError> {
    let (
        Head::Attached {
            reference: from, ..
        },
        Head::Attached { reference: to, .. },
    ) = (before, after)
    else {
        return Ok(None);
    };
    let (Some(old), Some(new)) = (refs::oid(before), refs::oid(after)) else {
        return Ok(None);
    };
    if from != to || old == new || !ancestor(repo, onto, &new, deadline)? {
        return Ok(None);
    }
    Ok(Some(RebaseChange::Landed(RefChange::new(
        before.clone(),
        after.clone(),
        Some(old),
    )?)))
}

fn already_landed(
    writing: &Writing<'_>,
    expect: &Expect,
) -> Result<Option<Applied>, RepositoryError> {
    refs::already_landed(writing, expect, |change| {
        if let Change::Rebase(RebaseChange::Landed(change)) = change {
            Some(change)
        } else {
            None
        }
    })
}

/// Settles a pending entry from Git alone. A rebase still in progress, or a
/// branch that does not contain `onto`, records nothing.
pub(super) fn landed(
    repo: &Repo,
    change: &RebaseChange,
    deadline: WriteDeadline,
) -> Result<Option<RebaseChange>, RepositoryError> {
    let RebaseChange::Pending { before, onto } = change else {
        return Ok(Some(change.clone()));
    };
    if rebasing(repo, deadline)? {
        return Ok(None);
    }
    landed_change(repo, before, onto, &repo.head(deadline)?, deadline)
}

pub(super) fn step(
    repo: &Repo,
    entry: &EntryObjects,
    change: &RebaseChange,
    direction: Direction,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    let RebaseChange::Landed(change) = change else {
        return Err(store::history_changed());
    };
    refs::restore_with(repo, entry, change, direction, Files::Follow, deadline)
}

fn state_dir(repo: &Repo) -> PathBuf {
    repo.git_dir.join("rebase-merge")
}

fn state_file(repo: &Repo, name: &str) -> Option<String> {
    fs::read_to_string(state_dir(repo).join(name))
        .ok()
        .map(|text| text.trim().to_owned())
}

/// The commits of a todo list, or `None` when a line is anything but a pick.
fn picks(todo: &str) -> Option<Vec<&str>> {
    todo.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut words = line.split_whitespace();
            match (words.next(), words.next()) {
                (Some("pick" | "p"), Some(commit)) => Some(commit),
                _ => None,
            }
        })
        .collect()
}

/// The single check for a rebase L1 Git can continue. Every merge-backend rebase
/// writes `rebase-merge/interactive`, so the todo list tells a plain one: every
/// command done and to do is a pick. Everything else stays an external operation:
/// another operation alongside, `rebase-apply`, an edit, exec, squash, fixup,
/// reword, or merge command, a detached rebase, and a stop with no `REBASE_HEAD` or
/// on a merge commit.
pub(super) fn in_flight(
    repo: &Repo,
    deadline: Deadline,
) -> Result<Option<RebaseOf>, RepositoryError> {
    if sync::in_progress(&repo.root, deadline)? != [InProgress::Rebase] {
        return Ok(None);
    }
    let file = |name| state_file(repo, name);
    let (Some(head_name), Some(onto), Some(orig_head), Some(done), Some(todo)) = (
        file("head-name"),
        file("onto"),
        file("orig-head"),
        file("done"),
        file("git-rebase-todo"),
    ) else {
        return Ok(None);
    };
    if picks(&done).is_none() || picks(&todo).is_none() {
        return Ok(None);
    }
    let (Ok(branch), Ok(onto), Ok(orig_head)) = (
        BranchRef::try_from(head_name),
        Oid::try_from(onto),
        Oid::try_from(orig_head),
    ) else {
        return Ok(None);
    };
    if !sync::pseudoref_exists(&repo.root, "REBASE_HEAD", deadline)? {
        return Ok(None);
    }
    let Some(step) = super::commit::resolve_within(repo, deadline, "REBASE_HEAD")? else {
        return Ok(None);
    };
    if replay::parents(repo, &step, deadline)?.len() > 1 {
        return Ok(None);
    }
    Ok(Some(RebaseOf {
        branch,
        onto,
        orig_head,
        step,
    }))
}

fn counts(repo: &Repo) -> Option<(u32, u32)> {
    let number = |name| state_file(repo, name)?.parse().ok();
    Some((number("msgnum")?, number("end")?))
}

/// The rebased branch's upstream when it points at `onto`, else a local branch,
/// else a remote-tracking one.
fn onto_name(
    repo: &Repo,
    of: &RebaseOf,
    deadline: WriteDeadline,
) -> Result<Option<String>, RepositoryError> {
    let upstream = git::line(&git::read(
        &repo.root,
        &["for-each-ref", "--format=%(upstream)", of.branch.as_str()],
        deadline.reads(),
    )?);
    let pointing = git::text(&git::read(
        &repo.root,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "--points-at",
            of.onto.as_str(),
            "refs/heads",
            "refs/remotes",
        ],
        deadline.reads(),
    )?);
    let names: Vec<_> = pointing
        .lines()
        .filter(|name| !name.ends_with("/HEAD"))
        .collect();
    Ok(if names.contains(&upstream.as_str()) {
        Some(upstream)
    } else {
        names
            .iter()
            .find(|name| name.starts_with("refs/heads/"))
            .or_else(|| names.first())
            .map(|name| (*name).to_owned())
    })
}

/// `None` unless `in_flight` answers and `merge-tree` can name the step's footprint.
pub(super) fn progress(
    repo: &Repo,
    deadline: WriteDeadline,
) -> Result<Option<RebaseProgress>, RepositoryError> {
    let Some(of) = in_flight(repo, deadline.reads())? else {
        return Ok(None);
    };
    let head = repo.head(deadline)?;
    let (Some(current), Some((done, total))) = (refs::oid(&head), counts(repo)) else {
        return Ok(None);
    };
    let Some(Paths {
        footprint,
        conflicted,
    }) = replay::paths(repo, &of.pick(), &current, deadline)?
    else {
        return Ok(None);
    };
    let Resolution {
        unresolved,
        staged,
        tree,
        empty,
    } = replay::resolution(repo, &current, deadline)?;
    Ok(Some(RebaseProgress {
        root: repo.root(),
        onto_name: onto_name(repo, &of, deadline)?,
        subject: replay::subject(repo, &of.step, deadline)?,
        branch: of.branch,
        onto: of.onto,
        orig_head: of.orig_head,
        step: of.step,
        done,
        total,
        head,
        footprint,
        conflicted,
        unresolved,
        staged,
        tree,
        empty,
    }))
}

/// Where the resolver's undo history lives while this step lasts: the folder a
/// cherry-pick of the step onto HEAD would use.
pub(super) fn journal(repo: &Repo, progress: &RebaseProgress) -> Result<PathBuf, RepositoryError> {
    let head = refs::oid(&progress.head).ok_or_else(git::malformed)?;
    replay::journal(repo, &progress.of().pick(), &head)
}

/// A rebase whose footprint `merge-tree` cannot name reads as an external
/// operation, so it passes as one does.
pub(super) fn admit(
    repo: &Repo,
    operation: &Operation,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    let Some(of) = in_flight(repo, deadline.reads())? else {
        return Ok(());
    };
    let Some(head) = refs::oid(&repo.head(deadline)?) else {
        return Ok(());
    };
    let Some(paths) = replay::paths(repo, &of.pick(), &head, deadline)? else {
        return Ok(());
    };
    replay::confine(
        "A rebase",
        ("Continue", "continue"),
        &paths.footprint,
        operation,
    )
}

fn stopped_on(progress: &RebaseProgress, output: &str) -> RepositoryError {
    let at = format!("commit {} of {}", progress.done, progress.total);
    if progress.unresolved.is_empty() {
        RepositoryError::new(
            ErrorKind::RebaseStopped {
                output: output.to_owned(),
            },
            format!(
                "Git stopped the rebase at {at} without committing it. The result is staged. Continue or abort the rebase."
            ),
        )
    } else {
        RepositoryError::new(
            ErrorKind::RebaseStopped {
                output: String::new(),
            },
            format!(
                "The rebase stopped on a conflict in {at}. Resolve it, then continue or abort the rebase."
            ),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Proceed {
    Continue,
    Skip,
}

impl Proceed {
    pub(super) const fn flag(self) -> &'static str {
        match self {
            Self::Continue => "--continue",
            Self::Skip => "--skip",
        }
    }
}

/// What the rest of the todo list writes once Git holds `from`, the result of the
/// step Continue commits or Skip drops.
fn remaining(repo: &Repo, from: &Oid, deadline: WriteDeadline) -> Result<Ahead, RepositoryError> {
    let todo = state_file(repo, "git-rebase-todo").unwrap_or_default();
    let Some(commits) = picks(&todo) else {
        return Ok(Ahead::default());
    };
    if commits.is_empty() {
        return Ok(Ahead::default());
    }
    let mut args = vec!["rev-list", "--no-walk=unsorted", "--end-of-options"];
    args.extend(commits);
    let picks = oids(repo, &args, deadline)?;
    ahead(repo, STEPPING, from, &picks, deadline)
}

/// Continues or skips the step Git stopped on. Both run on the global store and
/// record one entry for the whole rebase before Git runs, as Pull (Rebase) does.
/// It lands when this request ends the rebase, and it drops when Git stops on the
/// next step, so whichever request finishes the rebase holds its Undo.
pub(super) fn proceed(
    writing: &Writing<'_>,
    expect: &Expect,
    of: &RebaseOf,
    staged: &StagedStamp,
    tree: Option<&Oid>,
    how: Proceed,
) -> Result<Applied, RepositoryError> {
    let &Writing {
        repo,
        store,
        log,
        deadline,
        operation,
    } = writing;
    let before = of.before();
    if let Some(applied) = already_landed(
        writing,
        &Expect {
            head: before.clone(),
        },
    )? {
        return Ok(applied);
    }
    match in_flight(repo, deadline.reads())? {
        Some(found) if found == *of => {}
        Some(_) => {
            return Err(RepositoryError::stale(
                StaleReason::HeadMoved,
                "The rebase moved on to another commit since L1 Git showed it, so nothing changed. Refresh.",
            ));
        }
        None => {
            return Err(merge::refused(
                "No rebase that L1 Git can continue is in progress in this worktree. Refresh.",
            ));
        }
    }
    let head = repo.head_as_seen(expect, deadline)?;
    let current = refs::oid(&head).ok_or_else(git::malformed)?;
    replay::settle_journal(repo, &of.pick(), &current, deadline)?;
    merge::safe_index_for(repo, STEPPING, deadline)?;
    let (entries, stamp) = status::entries(&repo.root, Untracked::No, deadline.reads())?;
    if let Some(path) = entries.iter().find_map(|entry| match entry {
        StatusEntry::Unmerged { path, .. } => Some(path),
        StatusEntry::Ordinary { .. }
        | StatusEntry::Renamed { .. }
        | StatusEntry::Untracked { .. } => None,
    }) {
        return Err(merge::refused(format!(
            "{path} has a conflict. Mark it resolved before you continue."
        )));
    }
    let result = merge::staged_tree(repo, deadline)?;
    if stamp != *staged || tree.is_some_and(|tree| *tree != result) {
        return Err(RepositoryError::stale(
            StaleReason::StagedChanged,
            "The staged result changed since L1 Git showed it. Review it again before you continue.",
        ));
    }
    let empty = result == replay::tree_of(repo, &current, deadline)?;
    match how {
        Proceed::Continue if empty => {
            return Err(RepositoryError::new(
                ErrorKind::UnchangedPath,
                "The staged result matches HEAD, so this commit has nothing left to apply. Skip it instead.",
            ));
        }
        Proceed::Skip if !empty => {
            return Err(merge::refused(
                "The staged result differs from HEAD, and Skip would discard it. Continue the rebase instead.",
            ));
        }
        Proceed::Continue | Proceed::Skip => {}
    }
    if how == Proceed::Continue {
        let footprint = replay::known_footprint(repo, &of.pick(), &current, NAME, deadline)?;
        let extra = replay::outside(replay::staged_paths(repo, &current, deadline)?, &footprint);
        if !extra.is_empty() {
            return Err(merge::refused(format!(
                "Preserve these staged changes before you continue, because the commit being rebased does not change them: {}.",
                extra.join(", ")
            )));
        }
    }
    let edited: Vec<_> = replay::unstaged_paths(&entries).into_iter().collect();
    if !edited.is_empty() {
        return Err(merge::refused(match how {
            Proceed::Continue => format!(
                "These paths have unstaged edits, and Git continues a rebase only when every change is staged: {}. Stage them or undo the edits first.",
                edited.join(", ")
            ),
            Proceed::Skip => format!(
                "Skip would discard these unstaged edits: {}. Preserve them or undo the edits first.",
                edited.join(", ")
            ),
        }));
    }
    let collisions = remaining(repo, &result, deadline)?.colliding(repo, STEPPING, deadline)?;
    if !collisions.is_empty() {
        return Err(merge::refused(format!(
            "Preserve these untracked or ignored files first, because the rest of the rebase would write to their paths: {}.",
            collisions.join(", ")
        )));
    }
    let (applied, _, mut recorded) = store.record_with(repo, log, operation, |_| {
        Ok(RebaseChange::Pending {
            before: before.clone(),
            onto: of.onto.clone(),
        })
    })?;
    recorded.durable()?;
    let txn = RebaseTxn::begin(repo, deadline)?;
    let wrote = recorded.pending_on_err(txn.proceed(how).run(deadline))?;
    let txn = txn.renewed();
    let deadline = txn.runner().deadline();
    // A killed Git may have finished. The next request settles from Git's state.
    if wrote.code().is_none() {
        recorded.stay_pending();
        return Err(wrote.succeeded().err().unwrap_or_else(git::read_failed));
    }
    if !rebasing(repo, deadline)? {
        land(recorded, txn.runner(), &before, &of.onto)?;
        return if wrote.code() == Some(0) {
            Ok(applied)
        } else {
            Err(RepositoryError::new(
                ErrorKind::AfterHookFailed {
                    output: wrote.stderr().to_owned(),
                },
                format!(
                    "Git finished the rebase, but it reported a problem. Check the history. Undo puts {} back where it was.",
                    of.branch.name()
                ),
            ))
        };
    }
    Err(still(repo, of, &wrote, deadline)?)
}

/// Git ran and the rebase is still in progress: on the next step, still on this
/// one because Git did not commit it, or somewhere L1 Git cannot continue.
fn still(
    repo: &Repo,
    of: &RebaseOf,
    wrote: &Wrote,
    deadline: WriteDeadline,
) -> Result<RepositoryError, RepositoryError> {
    let said = stderr::summarize(wrote.stderr());
    let Some(now) = progress(repo, deadline)? else {
        return Ok(RepositoryError::new(
            ErrorKind::Conflict,
            format!(
                "The rebase stopped where L1 Git cannot continue it. Continue it with git rebase --continue or end it with git rebase --abort. Git said: {said}"
            ),
        ));
    };
    if now.step != of.step {
        return Ok(stopped_on(&now, wrote.stderr()));
    }
    Ok(RepositoryError::new(
        ErrorKind::RebaseStopped {
            output: wrote.stderr().to_owned(),
        },
        format!(
            "Git did not commit this step, so the rebase is still on commit {} of {} and the result stays staged. Fix what Git reported, then continue or abort the rebase.",
            now.done, now.total
        ),
    ))
}

/// Before Git runs, refuses what `--abort` would destroy that is not the rebase's
/// own work. Git resets the index and the tracked files to `orig_head`, so it drops
/// a staged change outside the step's footprint, an unstaged edit anywhere but a
/// conflicted path, and an ignored file at a path `orig_head` tracks. The commits
/// replayed so far and the step's resolution are the rebase's own. Nothing records
/// the abort, so Undo cannot put the rebase back.
pub(super) fn abort(
    repo: &Repo,
    of: &RebaseOf,
    head: &Head,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    let running = sync::in_progress(&repo.root, deadline.reads())?;
    if running.is_empty() {
        // A repeated abort finds the branch where the first one put it.
        return if repo.head(deadline)? == of.before() {
            Ok(())
        } else {
            Err(RepositoryError::stale(
                StaleReason::HeadMoved,
                "The rebase is no longer in progress, and it did not end with an abort. Refresh.",
            ))
        };
    }
    let Some(found) = in_flight(repo, deadline.reads())? else {
        return Err(merge::refused(format!(
            "{} is in progress in this worktree, and L1 Git cannot abort it. End it with Git.",
            refs::capitalized(running[0].name())
        )));
    };
    if found != *of || repo.head(deadline)? != *head {
        return Err(RepositoryError::stale(
            StaleReason::HeadMoved,
            "The rebase in progress changed since L1 Git showed it, so nothing changed. Refresh.",
        ));
    }
    let current = refs::oid(head).ok_or_else(git::malformed)?;
    replay::settle_journal(repo, &of.pick(), &current, deadline)?;
    merge::safe_index_for(repo, STEPPING, deadline)?;
    let Some(Paths {
        footprint,
        conflicted,
    }) = replay::paths(repo, &of.pick(), &current, deadline)?
    else {
        return Err(merge::refused(
            "L1 Git cannot work out which paths the rebase changes. End it with Git.",
        ));
    };
    let extra = replay::outside(replay::staged_paths(repo, &current, deadline)?, &footprint);
    if !extra.is_empty() {
        return Err(merge::refused(format!(
            "Abort would discard these staged changes, because the rebase does not change them: {}. Preserve them, then abort.",
            extra.join(", ")
        )));
    }
    let (entries, _) = status::entries(&repo.root, Untracked::No, deadline.reads())?;
    let edited = replay::outside(replay::unstaged_paths(&entries), &conflicted);
    if !edited.is_empty() {
        return Err(merge::refused(format!(
            "Abort would discard these unstaged edits, which resolve no conflict: {}. Preserve them, then abort.",
            edited.join(", ")
        )));
    }
    let mut restored = merge::names(
        repo,
        STEPPING,
        &[
            "diff-tree",
            "-r",
            "--no-renames",
            "--name-only",
            "-z",
            current.as_str(),
            of.orig_head.as_str(),
        ],
        deadline,
    )?;
    restored.extend(footprint);
    let collisions = merge::colliding_files(repo, STEPPING, &restored, deadline)?;
    if !collisions.is_empty() {
        return Err(merge::refused(format!(
            "Abort would overwrite these untracked or ignored files, because {} tracks their paths: {}. Preserve them, then abort.",
            of.branch.name(),
            collisions.join(", ")
        )));
    }
    let txn = RebaseTxn::begin(repo, deadline)?;
    let wrote = txn.abort().run(deadline)?;
    let deadline = deadline.renewed();
    wrote.succeeded()?;
    if rebasing(repo, deadline)? || repo.head(deadline)? != of.before() {
        return Err(RepositoryError::new(
            ErrorKind::GitFailed,
            "Git finished the abort, but the rebase or HEAD did not end as expected. Inspect the repository with Git.",
        ));
    }
    Ok(())
}
