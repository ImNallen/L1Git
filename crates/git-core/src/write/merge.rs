mod guard;
mod preflight;
mod record;
mod review;

use super::{
    Applied, BranchTip, CommitTxn, EntryId, MergeIndexTxn, MergeTxn, Published, RebaseOf,
    RebaseProgress, RebaseReview, ReplayKind, ReplayOf, ReplayProgress, ReplayReview, Repo, commit,
    files, index, rebase, refs, replay,
    store::{self, Identity, LockedStore, Objects},
};
use crate::{
    Coordinator, Head, Oid, RepositoryError, StagedStamp, StaleReason, StatusEntry,
    git::{self, Deadline, LocalWrite, WriteDeadline},
    repository,
    status::{self, Untracked},
    sync::{self, InProgress},
};
use guard::guard_refs;
pub(crate) use guard::operation_within;
pub(super) use guard::{Edit, admit, admit_step, edit, journal};
pub(super) use preflight::{
    ancestor, colliding, colliding_files, config, names, refused, safe_index_for, staged_tree,
    unresolved,
};
use preflight::{
    clean_tracked, nul_strings, ordinary_index, paths, refuse_untracked_collisions, safe_index,
    within_footprint,
};
use record::{Record, SessionPhase, base, directory, load, load_id, storage};
pub(super) use record::{checked_dir, persist, read};
pub(super) use review::exact_branch;
use review::review;
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeSource {
    pub reference: String,
    pub oid: Oid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeTracking {
    pub remote: String,
    pub merge: String,
    pub fetch: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MergeSelection {
    Upstream,
    Branch { reference: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MergeContext {
    Branch,
    Upstream { tracking: MergeTracking },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergePlan {
    UpToDate,
    FastForward,
    MergeCommit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MergePrediction {
    Clean,
    Conflict { paths: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeReview {
    pub root: String,
    pub destination: BranchTip,
    pub source: MergeSource,
    pub context: MergeContext,
    pub plan: MergePlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prediction: Option<MergePrediction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeAttention {
    ExternalOperation,
    RecoveryRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MergeAction {
    Start {
        review: MergeReview,
    },
    Finish {
        session: EntryId,
        staged: StagedStamp,
        tree: Oid,
        message: String,
    },
    Abort {
        session: EntryId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeSession {
    pub id: EntryId,
    pub review: MergeReview,
    pub footprint: Vec<String>,
    /// The paths that were unmerged when Git stopped, still listed after the
    /// user resolves them. `None` before Git ran, and for a session recorded
    /// before L1 Git kept this list, whose set nothing can recover.
    #[serde(default)]
    pub conflicted: Option<Vec<String>>,
    pub suggested_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MergeState {
    Idle,
    Active {
        session: MergeSession,
        unresolved: Vec<String>,
        staged: StagedStamp,
        tree: Option<Oid>,
        source_moved: bool,
    },
    Attention {
        session: Option<MergeSession>,
        reason: MergeAttention,
        message: String,
    },
    /// One cherry-pick or revert that Git holds in progress, wherever it started.
    Replay {
        progress: ReplayProgress,
    },
    /// One plain rebase that Git holds stopped on a step, wherever it started.
    Rebase {
        progress: RebaseProgress,
    },
}

/// What a list of repositories shows for one worktree, read without locks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OperationProbe {
    Idle,
    /// L1 Git's merge session. `attention` means it cannot continue as it is:
    /// it needs recovery, or the next `mergeState` would settle an interrupted
    /// step.
    Merge {
        attention: bool,
    },
    /// One cherry-pick or revert that L1 Git can finish, wherever it started.
    Replay {
        replay: ReplayKind,
    },
    /// One rebase that L1 Git can continue, wherever it started.
    Rebase,
    /// Operations L1 Git cannot finish, which always need attention.
    External {
        operations: Vec<InProgress>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MergeOutcome {
    UpToDate,
    FastForwarded {
        commit: Oid,
        problem: Option<String>,
    },
    Started {
        problem: Option<String>,
    },
    Finished {
        commit: Oid,
        problem: Option<String>,
    },
    Aborted,
    NotStarted {
        problem: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeReport {
    pub state: MergeState,
    pub outcome: MergeOutcome,
}

fn expected_head(session: &MergeSession) -> Head {
    Head::Attached {
        reference: session.review.destination.reference.as_str().into(),
        oid: session.review.destination.oid.as_str().into(),
    }
}

fn marker(repo: &Repo, name: &str) -> Result<Option<String>, RepositoryError> {
    match fs::read_to_string(repo.git_dir.join(name)) {
        Ok(text) => Ok(Some(text.trim().to_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(storage(error)),
    }
}

fn owned(repo: &Repo, record: &Record, deadline: Deadline) -> Result<bool, RepositoryError> {
    let operations = sync::in_progress(&repo.root, deadline)?;
    Ok(
        repository::head(&repo.root, deadline)? == expected_head(&record.session)
            && marker(repo, "MERGE_HEAD")?.as_deref()
                == Some(record.session.review.source.oid.as_str())
            && operations.len() == 1
            && operations[0].name() == "a merge"
            && marker(repo, "MERGE_AUTOSTASH")?.is_none(),
    )
}

fn baseline(
    repo: &Repo,
    record: &Record,
    deadline: WriteDeadline,
) -> Result<bool, RepositoryError> {
    Ok(repo.head(deadline)? == expected_head(&record.session)
        && sync::in_progress(&repo.root, deadline.reads())?.is_empty()
        && status::entries(&repo.root, Untracked::No, deadline.reads())?
            .0
            .is_empty()
        && marker(repo, "MERGE_AUTOSTASH")?.is_none())
}

fn landed(
    repo: &Repo,
    record: &Record,
    tree: &Oid,
    deadline: WriteDeadline,
) -> Result<Option<MergeOutcome>, RepositoryError> {
    let Head::Attached { reference, oid } = repo.head(deadline)? else {
        return Ok(None);
    };
    if reference != record.session.review.destination.reference.as_str()
        || !sync::in_progress(&repo.root, deadline.reads())?.is_empty()
    {
        return Ok(None);
    }
    let output = git::read(
        &repo.root,
        &["show", "-s", "--format=%P%n%T", &oid],
        deadline.reads(),
    )?;
    let text = git::text(&output);
    let mut lines = text.lines();
    let parents = format!(
        "{} {}",
        record.session.review.destination.oid.as_str(),
        record.session.review.source.oid.as_str()
    );
    if lines.next() != Some(parents.as_str()) {
        return Ok(None);
    }
    let problem = (lines.next() != Some(tree.as_str())).then(|| "Git created the merge commit with a different tree than the reviewed staged result. Inspect the commit before pushing.".to_owned());
    Ok(Some(MergeOutcome::Finished {
        commit: Oid::try_from(oid).map_err(|_| git::malformed())?,
        problem,
    }))
}

enum FastForwardResult {
    Unchanged,
    Advanced,
}

impl FastForwardResult {
    fn outcome(self, record: &Record, problem: Option<String>) -> MergeOutcome {
        match self {
            Self::Advanced => MergeOutcome::FastForwarded {
                commit: record.session.review.source.oid.clone(),
                problem,
            },
            Self::Unchanged => MergeOutcome::NotStarted {
                problem: problem.unwrap_or_else(|| "The interrupted fast-forward left the clean original destination. Review and start again.".into()),
            },
        }
    }
}

fn fast_forward_outcome(
    repo: &Repo,
    record: &Record,
    deadline: WriteDeadline,
) -> Result<Option<FastForwardResult>, RepositoryError> {
    let head = repo.head(deadline)?;
    let target = Head::Attached {
        reference: record.session.review.destination.reference.as_str().into(),
        oid: record.session.review.source.oid.as_str().into(),
    };
    safe_index(repo, deadline)?;
    if !sync::in_progress(&repo.root, deadline.reads())?.is_empty()
        || marker(repo, "MERGE_AUTOSTASH")?.is_some()
        || !status::entries(&repo.root, Untracked::No, deadline.reads())?
            .0
            .is_empty()
    {
        return Ok(None);
    }
    if head == target {
        Ok(Some(FastForwardResult::Advanced))
    } else if head == expected_head(&record.session) {
        Ok(Some(FastForwardResult::Unchanged))
    } else {
        Ok(None)
    }
}

fn reconcile(repo: &Repo, deadline: WriteDeadline) -> Result<Option<Record>, RepositoryError> {
    let Some(mut record) = load(repo)? else {
        return Ok(None);
    };
    match record.phase.clone() {
        SessionPhase::FastForwarding => {
            if let Some(outcome) = fast_forward_outcome(repo, &record, deadline)? {
                record.close(repo, outcome.outcome(&record, None))?;
            }
        }
        SessionPhase::Starting if baseline(repo, &record, deadline)? => {
            record.close(repo, MergeOutcome::NotStarted { problem: "The interrupted merge did not change the clean starting state. Review and start again.".into() })?;
        }
        SessionPhase::Finishing { tree } => {
            if let Some(mut outcome) = landed(repo, &record, &tree, deadline)? {
                if let MergeOutcome::Finished { problem, .. } = &mut outcome {
                    problem.get_or_insert_with(|| "The merge commit landed during an interrupted Finish. Inspect it before pushing.".into());
                }
                record.close(repo, outcome)?;
            } else if owned(repo, &record, deadline.reads())? {
                record.phase = SessionPhase::Active;
                record.save(repo)?;
            }
        }
        SessionPhase::Aborting if baseline(repo, &record, deadline)? => {
            record.close(repo, MergeOutcome::Aborted)?;
        }
        SessionPhase::Starting
        | SessionPhase::Active
        | SessionPhase::Aborting
        | SessionPhase::Closed { .. } => {}
    }
    Ok(Some(record))
}

fn state(
    repo: &Repo,
    record: Option<&Record>,
    deadline: WriteDeadline,
) -> Result<MergeState, RepositoryError> {
    if let Some(record) = record {
        match &record.phase {
            SessionPhase::Closed { .. } => {}
            SessionPhase::Active if owned(repo, record, deadline.reads())? => {
                let (entries, staged) =
                    status::entries(&repo.root, Untracked::No, deadline.reads())?;
                let unresolved = unresolved(&entries);
                let tree = if unresolved.is_empty() {
                    Some(staged_tree(repo, deadline)?)
                } else {
                    None
                };
                let current =
                    commit::resolve(repo, deadline, &record.session.review.source.reference)?;
                return Ok(MergeState::Active {
                    session: record.session.clone(),
                    unresolved,
                    staged,
                    tree,
                    source_moved: current.as_ref() != Some(&record.session.review.source.oid),
                });
            }
            SessionPhase::Starting
            | SessionPhase::FastForwarding
            | SessionPhase::Active
            | SessionPhase::Finishing { .. }
            | SessionPhase::Aborting => {
                return Ok(MergeState::Attention { session: Some(record.session.clone()), reason: MergeAttention::RecoveryRequired, message: "Merge recovery needs attention. Git's state does not prove a safe continuation or the merge-owned paths. Preserve the session files and resolve the operation externally; L1 Git will not reset or guess.".into() });
            }
        }
    }
    if let Some(progress) = replay::progress(repo, deadline)? {
        return Ok(MergeState::Replay { progress });
    }
    if let Some(progress) = rebase::progress(repo, deadline)? {
        return Ok(MergeState::Rebase { progress });
    }
    let operations = sync::in_progress(&repo.root, deadline.reads())?;
    if operations.is_empty() {
        Ok(MergeState::Idle)
    } else {
        Ok(MergeState::Attention {
            session: None,
            reason: MergeAttention::ExternalOperation,
            message: external_operation_message(&operations),
        })
    }
}

fn external_operation_message(operations: &[InProgress]) -> String {
    let command = if !operations.contains(&InProgress::Sequence) {
        None
    } else if operations.contains(&InProgress::CherryPick) {
        Some("cherry-pick")
    } else if operations.contains(&InProgress::Revert) {
        Some("revert")
    } else {
        None
    };
    if let Some(command) = command {
        return format!(
            "A {command} of several commits is in progress. Continue it with git {command} --continue or end it with git {command} --abort, then refresh."
        );
    }
    if operations == [InProgress::Rebase] {
        return "A rebase is in progress. Continue it with git rebase --continue or end it with git rebase --abort, then refresh.".to_owned();
    }
    let names: Vec<_> = operations
        .iter()
        .map(|operation| operation.name())
        .collect();
    let (verb, them) = if names.len() == 1 {
        ("is", "it")
    } else {
        ("are", "them")
    };
    format!(
        "{} {verb} in progress. Finish or abort {them} with Git, then refresh.",
        refs::capitalized(&names.join(" and ")),
    )
}

fn failed_hook(path: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Event {
        event: String,
        sid: String,
        child_id: Option<u64>,
        child_class: Option<String>,
        hook_name: Option<String>,
        code: Option<i64>,
    }
    let mut hooks = std::collections::HashMap::new();
    for line in fs::read_to_string(path).ok()?.lines() {
        let Ok(event) = serde_json::from_str::<Event>(line) else {
            continue;
        };
        if event.sid.contains('/') {
            continue;
        }
        if event.event == "child_start" && event.child_class.as_deref() == Some("hook") {
            if let (Some(id), Some(name)) = (event.child_id, event.hook_name) {
                hooks.insert(id, name);
            }
        } else if event.event == "child_exit"
            && event.code.is_some_and(|code| code != 0)
            && let Some(name) = event.child_id.and_then(|id| hooks.get(&id))
        {
            return Some(format!(
                "The {name} hook failed. Inspect the merge commit before pushing."
            ));
        }
    }
    None
}

fn index_paths(
    txn: &MergeIndexTxn<'_>,
    parent: &Oid,
    deadline: WriteDeadline,
) -> Result<Vec<String>, RepositoryError> {
    let output = txn
        .runner()
        .git(&[
            "diff-index",
            "--cached",
            "--no-renames",
            "--name-only",
            "-z",
            parent.as_str(),
            "--",
        ])
        .run(deadline)?
        .succeeded()?;
    nul_strings(&output, git::malformed)
}

fn aborted_index(
    repo: &Repo,
    record: &Record,
    txn: &MergeIndexTxn<'_>,
    deadline: WriteDeadline,
) -> Result<bool, RepositoryError> {
    if repo.head(deadline)? != expected_head(&record.session)
        || !sync::in_progress(&repo.root, deadline.reads())?.is_empty()
        || marker(repo, "MERGE_AUTOSTASH")?.is_some()
        || !index_paths(txn, &record.session.review.destination.oid, deadline)?.is_empty()
    {
        return Ok(false);
    }
    let changed = txn
        .runner()
        .git(&["diff-files", "--name-only", "-z", "--no-ext-diff", "--"])
        .run(deadline)?
        .succeeded()?;
    Ok(changed
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .all(|path| {
            !record
                .session
                .footprint
                .iter()
                .any(|owned| owned.as_bytes() == path)
        }))
}

impl Coordinator {
    fn merge_locked<T>(
        &self,
        path: &str,
        write: LocalWrite,
        work: impl FnOnce(&Repo, &LockedStore, WriteDeadline) -> Result<T, RepositoryError>,
    ) -> Result<T, RepositoryError> {
        let deadline = self.write_deadline(write);
        let repo = Repo::open(path, deadline.reads())?;
        self.gated(&repo.common_dir, || {
            self.writing(&repo.common_dir, || {
                let base = LockedStore::lock(self.undo_dir(), &repo.common_dir, deadline.reads())?;
                work(&repo, &base, deadline.renewed())
            })
        })
    }

    /// `merge_locked` for a read: it waits for the gate and the write lock the
    /// same way, so it sees no fetch or write half done, but the watcher does
    /// not count it as L1 Git's own change to the repository.
    fn merge_read<T>(
        &self,
        path: &str,
        write: LocalWrite,
        work: impl FnOnce(&Repo, WriteDeadline) -> Result<T, RepositoryError>,
    ) -> Result<T, RepositoryError> {
        let deadline = self.write_deadline(write);
        let repo = Repo::open(path, deadline.reads())?;
        self.read_under_gate(&repo.common_dir, || {
            self.read_under_write_lock(&repo.common_dir, || {
                let _base = LockedStore::lock(self.undo_dir(), &repo.common_dir, deadline.reads())?;
                work(&repo, deadline.renewed())
            })
        })
    }

    pub(crate) fn guard_merge_refs<T>(
        &self,
        path: &Path,
        names: &[String],
        work: impl FnOnce() -> Result<T, RepositoryError>,
    ) -> Result<T, RepositoryError> {
        let deadline = self.write_deadline(LocalWrite::MergeStart);
        let repo = Repo::open(
            path.to_str()
                .ok_or_else(|| storage("Invalid worktree path."))?,
            deadline.reads(),
        )?;
        let _base = LockedStore::lock(self.undo_dir(), &repo.common_dir, deadline.reads())?;
        guard_refs(&repo, names, deadline.renewed())?;
        work()
    }

    pub fn review_merge(
        &self,
        path: &str,
        selection: &MergeSelection,
    ) -> Result<MergeReview, RepositoryError> {
        self.merge_read(path, LocalWrite::MergeStart, |repo, deadline| {
            let record = reconcile(repo, deadline)?;
            if state(repo, record.as_ref(), deadline)? != MergeState::Idle {
                return Err(refused(
                    "Finish or resolve the current Git operation before starting a merge.",
                ));
            }
            review(repo, selection, deadline)
        })
    }

    /// Says what rebasing the checked-out branch onto `reference`, a local or
    /// remote-tracking branch, would do, or why L1 Git refuses it. Changes nothing
    /// but `merge-tree`'s loose objects.
    pub fn review_rebase(
        &self,
        path: &str,
        reference: &str,
    ) -> Result<RebaseReview, RepositoryError> {
        self.merge_read(path, LocalWrite::Rebase, |repo, deadline| {
            let record = reconcile(repo, deadline)?;
            if state(repo, record.as_ref(), deadline)? != MergeState::Idle {
                return Err(refused(
                    "Finish or abort the operation in progress in this worktree before you rebase.",
                ));
            }
            rebase::review(repo, reference, deadline)
        })
    }

    pub fn merge_state(&self, path: &str) -> Result<MergeState, RepositoryError> {
        self.merge_read(
            path,
            LocalWrite::MergeStart,
            |repo, deadline| match reconcile(repo, deadline) {
                Ok(record) => state(repo, record.as_ref(), deadline),
                Err(error) => Ok(MergeState::Attention {
                    session: None,
                    reason: MergeAttention::RecoveryRequired,
                    message: error.message,
                }),
            },
        )
    }

    /// Says what applying `of` to the checked-out branch would do, or why L1 Git
    /// refuses it. Changes nothing but `merge-tree`'s loose objects.
    pub fn review_replay(
        &self,
        path: &str,
        of: &ReplayOf,
    ) -> Result<ReplayReview, RepositoryError> {
        self.merge_read(path, LocalWrite::ReplayStart, |repo, deadline| {
            if let Some(record) = reconcile(repo, deadline)?
                && !matches!(record.phase, SessionPhase::Closed { .. })
            {
                return Err(refused(
                    "Finish or resolve the current merge before you start a cherry-pick or revert.",
                ));
            }
            replay::review(repo, of, deadline)
        })
    }

    /// Ends the cherry-pick or revert Git holds in progress, and answers the state
    /// after it. With nothing in progress this runs nothing and answers `Idle`.
    pub fn abort_replay(
        &self,
        path: &str,
        of: &ReplayOf,
        head: &Head,
    ) -> Result<MergeState, RepositoryError> {
        self.merge_locked(path, LocalWrite::ReplayAbort, |repo, _, deadline| {
            replay::abort(repo, of, head, deadline)?;
            let deadline = deadline.renewed();
            let record = reconcile(repo, deadline)?;
            state(repo, record.as_ref(), deadline)
        })
    }

    /// Ends the rebase Git holds in progress with `git rebase --abort`, which puts
    /// the branch back where the rebase began, and answers the state after it.
    pub fn abort_rebase(
        &self,
        path: &str,
        of: &RebaseOf,
        head: &Head,
    ) -> Result<MergeState, RepositoryError> {
        self.merge_locked(path, LocalWrite::RebaseAbort, |repo, _, deadline| {
            rebase::abort(repo, of, head, deadline)?;
            let deadline = deadline.renewed();
            let record = reconcile(repo, deadline)?;
            state(repo, record.as_ref(), deadline)
        })
    }

    pub fn merge(&self, path: &str, action: &MergeAction) -> Result<MergeReport, RepositoryError> {
        let write = match action {
            MergeAction::Start { .. } => LocalWrite::MergeStart,
            MergeAction::Finish { .. } => LocalWrite::MergeFinish,
            MergeAction::Abort { .. } => LocalWrite::MergeAbort,
        };
        let work = |repo: &Repo, base_store: &LockedStore, deadline: WriteDeadline| {
            let current = reconcile(repo, deadline)?;
            match action {
                MergeAction::Start { review } => {
                    start(repo, base_store, current.as_ref(), review, deadline)
                }
                MergeAction::Finish {
                    session,
                    staged,
                    tree,
                    message,
                } => continue_session(
                    repo,
                    current.as_ref(),
                    *session,
                    Ending::Finish {
                        staged,
                        tree,
                        message,
                    },
                    deadline,
                ),
                MergeAction::Abort { session } => {
                    continue_session(repo, current.as_ref(), *session, Ending::Abort, deadline)
                }
            }
        };
        let (report, published): (_, Option<Published>) = self.merge_locked(path, write, work)?;
        if let Some(published) = published {
            published.run_hook();
        }
        Ok(report)
    }
}

enum Ending<'a> {
    Finish {
        staged: &'a StagedStamp,
        tree: &'a Oid,
        message: &'a str,
    },
    Abort,
}

fn idle(outcome: MergeOutcome) -> (MergeReport, Option<Published>) {
    (
        MergeReport {
            state: MergeState::Idle,
            outcome,
        },
        None,
    )
}

fn start(
    repo: &Repo,
    base_store: &LockedStore,
    current: Option<&Record>,
    shown: &MergeReview,
    deadline: WriteDeadline,
) -> Result<(MergeReport, Option<Published>), RepositoryError> {
    if state(repo, current, deadline)? != MergeState::Idle {
        return Err(refused(
            "Finish or resolve the current Git operation first.",
        ));
    }
    base_store.settled_log(repo, deadline)?;
    let selection = match &shown.context {
        MergeContext::Branch => MergeSelection::Branch {
            reference: shown.source.reference.clone(),
        },
        MergeContext::Upstream { .. } => MergeSelection::Upstream,
    };
    if review(repo, &selection, deadline)? != *shown {
        return Err(RepositoryError::stale(
            StaleReason::HeadMoved,
            "The reviewed destination, source, tracking configuration, or conflict forecast changed. Review the merge again.",
        ));
    }
    guard_refs(
        repo,
        &[shown.destination.reference.as_str().to_owned()],
        deadline,
    )?;
    safe_index(repo, deadline)?;

    if !config(
        repo,
        &format!("branch.{}.mergeOptions", shown.destination.reference.name()),
        deadline,
    )?
    .is_empty()
        || !config(repo, "pull.twohead", deadline)?.is_empty()
    {
        return Err(refused(
            "Managed merges require the default merge strategy options. Run the configured merge with Git instead.",
        ));
    }
    clean_tracked(repo, deadline)?;
    refuse_untracked_collisions(repo, &shown.source.oid, deadline)?;
    if shown.plan == MergePlan::UpToDate {
        return Ok(idle(MergeOutcome::UpToDate));
    }
    let txn = if shown.plan == MergePlan::MergeCommit {
        let txn = MergeIndexTxn::begin(repo, deadline)?;
        ordinary_index(&index::read(txn.runner())?, "Merge")?;
        Some(txn)
    } else {
        None
    };
    if review(repo, &selection, deadline)? != *shown {
        return Err(refused(
            "The reviewed source or destination changed. Review again.",
        ));
    }
    clean_tracked(repo, deadline)?;
    for dir in [repo.git_dir.join("l1git"), base(repo)] {
        checked_dir(&dir)?;
    }
    let id = EntryId::after(current.map(|record| record.session.id));
    checked_dir(&directory(repo, id))?;
    let mut record = Record {
        version: 2,
        identity: Identity::of(&repo.git_dir)?,
        session: MergeSession {
            id,
            review: shown.clone(),
            footprint: Vec::new(),
            conflicted: None,
            suggested_message: format!(
                "Merge {} into {}",
                shown.source.reference,
                shown.destination.reference.name()
            ),
        },
        phase: if shown.plan == MergePlan::FastForward {
            SessionPhase::FastForwarding
        } else {
            SessionPhase::Starting
        },
    };
    record.keep(
        repo,
        deadline,
        vec![shown.destination.oid.clone(), shown.source.oid.clone()],
    )?;
    record.save(repo)?;
    persist(&base(repo).join("current.json"), &id)?;
    if shown.plan == MergePlan::FastForward {
        let txn = MergeTxn::begin(repo, deadline)?;
        let trace = directory(repo, id).join("fast-forward.json");
        let refs = trace.with_extension("refs");
        let result = txn
            .fast_forward(&shown.source.oid)
            .traces(&trace, &refs)
            .run(deadline)
            .and_then(|wrote| wrote.succeeded());
        let deadline = deadline.renewed();
        let observed = fast_forward_outcome(repo, &record, deadline);
        if let Ok(Some(observed)) = observed {
            let problem = result
                .err()
                .map(|error| error.message)
                .or_else(|| failed_hook(&trace));
            let outcome = observed.outcome(&record, problem);
            record.close(repo, outcome.clone())?;
            return Ok(idle(outcome));
        }
        let state = state(repo, Some(&record), deadline)?;
        if repo.head(deadline)?
            == (Head::Attached {
                reference: shown.destination.reference.as_str().into(),
                oid: shown.source.oid.as_str().into(),
            })
        {
            return Ok((MergeReport { state, outcome: MergeOutcome::FastForwarded { commit: shown.source.oid.clone(), problem: Some("The destination advanced, but its index or worktree needs attention. Preserve the session evidence and inspect it externally.".into()) } }, None));
        }
        return Err(refused(
            "Fast-forward recovery needs attention. Preserve the session evidence; no reset was attempted.",
        ));
    }
    let txn = txn.ok_or_else(|| refused("Missing three-way merge index."))?;
    let ran = txn.start(&shown.source.oid).run(deadline);
    let deadline = deadline.renewed();
    if owned(repo, &record, deadline.reads())? {
        if ran.is_err() {
            return Err(refused(
                "Merge was interrupted. Its affected paths cannot be proved; preserve the session and resolve it externally.",
            ));
        }
        record.session.footprint = index_paths(&txn, &shown.destination.oid, deadline)?;
        let conflicted = index::read(txn.runner())?
            .into_iter()
            .filter(|(_, entries)| entries.iter().any(|entry| entry.stage != 0))
            .map(|(path, _)| String::from_utf8(path).map_err(|_| git::malformed()))
            .collect::<Result<Vec<_>, _>>()?;
        let conflicts = !conflicted.is_empty();
        record.session.conflicted = Some(conflicted);
        let problem = match ran {
            Ok(wrote) if wrote.code() == Some(1) && conflicts => None,
            result => result
                .and_then(|wrote| wrote.succeeded())
                .err()
                .map(|error| error.message),
        };
        record.save(repo)?;
        let published = txn.publish()?;
        record.phase = SessionPhase::Active;
        record.save(repo)?;
        return Ok((
            MergeReport {
                state: state(repo, Some(&record), deadline)?,
                outcome: MergeOutcome::Started { problem },
            },
            Some(published),
        ));
    }
    let problem = ran.and_then(|wrote| wrote.succeeded()).err().map_or_else(
        || "Git did not leave the reviewed merge active.".into(),
        |error| error.message,
    );
    if baseline(repo, &record, deadline)? {
        let outcome = MergeOutcome::NotStarted { problem };
        record.close(repo, outcome.clone())?;
        return Ok(idle(outcome));
    }
    Err(refused(format!(
        "{problem} Merge recovery needs attention. No automatic reset was attempted."
    )))
}

fn continue_session(
    repo: &Repo,
    current: Option<&Record>,
    id: EntryId,
    ending: Ending<'_>,
    deadline: WriteDeadline,
) -> Result<(MergeReport, Option<Published>), RepositoryError> {
    let mut record = load_id(repo, id)?;
    if let SessionPhase::Closed { outcome } = &record.phase {
        return Ok((
            MergeReport {
                state: state(repo, current, deadline)?,
                outcome: outcome.clone(),
            },
            None,
        ));
    }
    if current.map(|record| record.session.id) != Some(id)
        || !matches!(record.phase, SessionPhase::Active)
        || !owned(repo, &record, deadline.reads())?
    {
        return Err(refused(
            "The merge session changed or needs recovery. Refresh and inspect its state before continuing.",
        ));
    }
    let journal = LockedStore::lock(
        &directory(repo, id).join("undo"),
        &repo.common_dir,
        deadline.reads(),
    )?;
    journal.settled_log(repo, deadline)?;
    safe_index(repo, deadline)?;
    let (entries, stamp) = status::entries(&repo.root, Untracked::No, deadline.reads())?;
    within_footprint(&record.session, paths(&entries))?;
    match ending {
        Ending::Finish {
            staged,
            tree,
            message,
        } => {
            if message.trim().is_empty() {
                return Err(refused("Write a merge commit message."));
            }
            if entries
                .iter()
                .any(|entry| matches!(entry, StatusEntry::Unmerged { .. }))
            {
                return Err(refused(
                    "Resolve and stage every conflict before finishing the merge.",
                ));
            }
            if stamp != *staged || staged_tree(repo, deadline)? != *tree {
                return Err(RepositoryError::stale(
                    StaleReason::StagedChanged,
                    "The staged merge result changed. Review it again before finishing.",
                ));
            }
            if !git::read(
                &repo.root,
                &["diff", "--name-only", "-z", "--no-ext-diff"],
                deadline.reads(),
            )?
            .is_empty()
            {
                return Err(refused(
                    "Stage or preserve the remaining tracked edits before finishing the merge.",
                ));
            }
            record.keep(repo, deadline, vec![tree.clone()])?;
            record.phase = SessionPhase::Finishing { tree: tree.clone() };
            record.save(repo)?;
            let txn = CommitTxn::begin(repo, deadline)?;
            record.objects(repo).bring_back(
                txn.runner(),
                &Objects::exact(vec![
                    record.session.review.destination.oid.clone(),
                    record.session.review.source.oid.clone(),
                ]),
            )?;
            let trace = directory(repo, record.session.id)
                .join(format!("finish-{}.json", EntryId::after(None)));
            let refs = trace.with_extension("refs");
            let result = txn
                .commit(&["--allow-empty"], message)
                .traces(&trace, &refs)
                .run(deadline)
                .and_then(|wrote| wrote.succeeded());
            let deadline = deadline.renewed();
            if let Some(mut outcome) = landed(repo, &record, tree, deadline)? {
                if let MergeOutcome::Finished { problem, .. } = &mut outcome
                    && let Err(error) = result
                {
                    *problem = Some(format!(
                        "The merge commit landed, but {} {}",
                        error.message,
                        problem
                            .as_deref()
                            .unwrap_or("Inspect the commit before pushing.")
                    ));
                }
                if let MergeOutcome::Finished { problem, .. } = &mut outcome
                    && let Some(hook) = failed_hook(&trace)
                {
                    *problem = Some(format!(
                        "{} {hook}",
                        problem.as_deref().unwrap_or("The merge commit landed.")
                    ));
                }
                record.close(repo, outcome.clone())?;
                return Ok((
                    MergeReport {
                        state: state(repo, Some(&record), deadline)?,
                        outcome,
                    },
                    None,
                ));
            }
            if owned(repo, &record, deadline.reads())? {
                record.phase = SessionPhase::Active;
                record.save(repo)?;
            }
            Err(result.err().unwrap_or_else(|| refused("Git did not create the reviewed merge commit. Inspect the merge state before retrying.")))
        }
        Ending::Abort => {
            let txn = MergeIndexTxn::begin(repo, deadline)?;
            ordinary_index(&index::read(txn.runner())?, "Merge")?;
            within_footprint(
                &record.session,
                paths(&status::entries(&repo.root, Untracked::No, deadline.reads())?.0),
            )?;
            if !owned(repo, &record, deadline.reads())? {
                return Err(refused(
                    "The merge changed before Abort acquired index ownership. Refresh and inspect its state.",
                ));
            }
            if marker(repo, "ORIG_HEAD")?.as_deref()
                != Some(record.session.review.destination.oid.as_str())
            {
                return Err(refused(
                    "ORIG_HEAD changed outside this merge. Abort is unsafe; preserve your work and resolve it externally.",
                ));
            }
            record.phase = SessionPhase::Aborting;
            record.save(repo)?;
            // Restored index rows have no stat cache; refresh it before Git's reset-merge check.
            let refreshed = txn
                .runner()
                .git(&["update-index", "--refresh"])
                .run(deadline)?;
            if !matches!(refreshed.code(), Some(0 | 1)) {
                refreshed.succeeded()?;
            }
            let result = txn
                .abort()
                .run(deadline)
                .and_then(|wrote| wrote.succeeded());
            let deadline = deadline.renewed();
            if aborted_index(repo, &record, &txn, deadline)? {
                let published = txn.publish()?;
                record.close(repo, MergeOutcome::Aborted)?;
                return Ok((
                    MergeReport {
                        state: MergeState::Idle,
                        outcome: MergeOutcome::Aborted,
                    },
                    Some(published),
                ));
            }
            Err(result.err().unwrap_or_else(|| refused("Git did not restore the clean starting state. Preserve your work and inspect the merge externally.")))
        }
    }
}

#[cfg(test)]
mod tests;
