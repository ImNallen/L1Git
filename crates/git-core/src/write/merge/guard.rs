use super::{
    MergeState, OperationProbe, owned,
    preflight::{paths, refused, within_footprint},
    reconcile,
    record::{SessionPhase, directory, load},
    state,
};
use crate::{
    ErrorKind, Head, RepositoryError,
    git::{self, Deadline, WriteDeadline},
    repository, sync,
    write::{Change, Operation, Repo, rebase, refs, replay},
};
use std::{collections::BTreeSet, path::PathBuf};

pub(crate) fn operation_within(
    path: &str,
    deadline: Deadline,
) -> Result<OperationProbe, RepositoryError> {
    let repo = Repo::open(path, deadline)?;
    match load(&repo) {
        Ok(Some(record)) if !matches!(record.phase, SessionPhase::Closed { .. }) => {
            let ready =
                matches!(record.phase, SessionPhase::Active) && owned(&repo, &record, deadline)?;
            return Ok(OperationProbe::Merge { attention: !ready });
        }
        Ok(_) => {}
        Err(_) => return Ok(OperationProbe::Merge { attention: true }),
    }
    if let Some(of) = replay::in_flight(&repo, deadline)? {
        return Ok(OperationProbe::Replay { replay: of.kind });
    }
    if rebase::in_flight(&repo, deadline)?.is_some() {
        return Ok(OperationProbe::Rebase);
    }
    let operations = sync::in_progress(&repo.root, deadline)?;
    Ok(if operations.is_empty() {
        OperationProbe::Idle
    } else {
        OperationProbe::External { operations }
    })
}

pub(crate) fn journal(
    repo: &Repo,
    deadline: WriteDeadline,
) -> Result<Option<PathBuf>, RepositoryError> {
    let record = reconcile(repo, deadline)?;
    match state(repo, record.as_ref(), deadline)? {
        MergeState::Active { session, .. } => Ok(Some(directory(repo, session.id).join("undo"))),
        MergeState::Attention {
            session: Some(_),
            message,
            ..
        } => Err(refused(message)),
        MergeState::Replay { progress } => {
            let head = refs::oid(&progress.destination).ok_or_else(git::malformed)?;
            replay::journal(repo, &progress.of(), &head).map(Some)
        }
        MergeState::Rebase { progress } => rebase::journal(repo, &progress).map(Some),
        MergeState::Idle => {
            replay::sweep(repo, None);
            Ok(None)
        }
        MergeState::Attention { session: None, .. } => Ok(None),
    }
}

pub(crate) fn admit(
    repo: &Repo,
    operation: &Operation,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    guard_branches(repo, operation, deadline)?;
    let record = reconcile(repo, deadline)?;
    if let Some(record) = record
        && !matches!(record.phase, SessionPhase::Closed { .. })
    {
        if !matches!(record.phase, SessionPhase::Active) || !owned(repo, &record, deadline.reads())?
        {
            return Err(refused(
                "The merge needs recovery before more changes are safe.",
            ));
        }
        match edit(operation) {
            Edit::Paths(changed) => within_footprint(&record.session, changed)?,
            Edit::Finish | Edit::Refused => {
                return Err(refused(
                    "A managed merge is active. Only resolution and index edits within its affected paths are available until Finish or Abort.",
                ));
            }
        }
    }
    replay::admit(repo, operation, deadline)?;
    rebase::admit(repo, operation, deadline)
}

pub(crate) enum Edit {
    Paths(BTreeSet<String>),
    Finish,
    Refused,
}

pub(crate) fn edit(operation: &Operation) -> Edit {
    match operation {
        Operation::SaveConflict { path, .. }
        | Operation::ResolveWhole { path, .. }
        | Operation::StageHunk { path, .. }
        | Operation::UnstageHunk { path, .. }
        | Operation::StageLines { path, .. }
        | Operation::UnstageLines { path, .. } => Edit::Paths(BTreeSet::from([path.clone()])),
        Operation::StageFiles { entries } | Operation::UnstageFiles { entries } => {
            Edit::Paths(paths(entries))
        }
        Operation::FinishReplay { .. }
        | Operation::ContinueRebase { .. }
        | Operation::SkipRebase { .. } => Edit::Finish,
        Operation::Commit { .. }
        | Operation::Amend { .. }
        | Operation::EditMessage { .. }
        | Operation::Replay { .. }
        | Operation::Discard { .. }
        | Operation::DiscardHunk { .. }
        | Operation::DiscardLines { .. }
        | Operation::CreateBranch { .. }
        | Operation::RenameBranch { .. }
        | Operation::DeleteBranch { .. }
        | Operation::Checkout { .. }
        | Operation::CreateTag { .. }
        | Operation::DeleteTag { .. }
        | Operation::StashPush { .. }
        | Operation::StashApply { .. }
        | Operation::StashPop { .. }
        | Operation::StashDrop { .. }
        | Operation::Rebase { .. } => Edit::Refused,
    }
}

fn branch_names(
    repo: &Repo,
    operation: &Operation,
    deadline: WriteDeadline,
) -> Result<Vec<String>, RepositoryError> {
    Ok(match operation {
        Operation::RenameBranch { branch, to } => {
            vec![branch.reference.as_str().into(), format!("refs/heads/{to}")]
        }
        Operation::DeleteBranch { branch } => vec![branch.reference.as_str().into()],
        Operation::CreateBranch { name, .. } => vec![format!("refs/heads/{name}")],
        Operation::Rebase { branch, .. } => vec![branch.as_str().into()],
        Operation::Commit { .. }
        | Operation::Amend { .. }
        | Operation::EditMessage { .. }
        | Operation::Replay { .. } => match repo.head(deadline)? {
            Head::Attached { reference, .. } => vec![reference],
            Head::Detached { .. } | Head::Unborn { .. } => Vec::new(),
        },
        // Finish, Continue, and Skip move the branch their own operation holds,
        // which `guard_refs` refuses.
        Operation::FinishReplay { .. }
        | Operation::ContinueRebase { .. }
        | Operation::SkipRebase { .. }
        | Operation::SaveConflict { .. }
        | Operation::ResolveWhole { .. }
        | Operation::StageFiles { .. }
        | Operation::UnstageFiles { .. }
        | Operation::Discard { .. }
        | Operation::StageHunk { .. }
        | Operation::UnstageHunk { .. }
        | Operation::StageLines { .. }
        | Operation::UnstageLines { .. }
        | Operation::DiscardHunk { .. }
        | Operation::DiscardLines { .. }
        | Operation::Checkout { .. }
        | Operation::CreateTag { .. }
        | Operation::DeleteTag { .. }
        | Operation::StashPush { .. }
        | Operation::StashApply { .. }
        | Operation::StashPop { .. }
        | Operation::StashDrop { .. } => Vec::new(),
    })
}

fn guard_branches(
    repo: &Repo,
    operation: &Operation,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    let names = branch_names(repo, operation, deadline)?;
    if names.is_empty() {
        return Ok(());
    }
    guard_refs(repo, &names, deadline)
}

pub(super) fn guard_refs(
    repo: &Repo,
    names: &[String],
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    for listed in repository::worktree_records(&repo.root, deadline.reads())? {
        let path = &listed.listed;
        let related = listed
            .branch()
            .is_some_and(|branch| names.iter().any(|name| name == branch));
        let target = match repo.worktree(path, deadline.reads()) {
            Err(error) if error.kind == ErrorKind::MissingPath && !related => continue,
            result => result?,
        };
        if let Some(record) = reconcile(&target, deadline)?
            && !matches!(record.phase, SessionPhase::Closed { .. })
            && names
                .iter()
                .any(|name| name == record.session.review.destination.reference.as_str())
        {
            return Err(refused(format!(
                "{} is the destination of an unfinished merge in {}. Finish or abort it before changing that branch.",
                record.session.review.destination.reference.as_str(),
                path
            )));
        }
        if let Some(of) = replay::in_flight(&target, deadline.reads())?
            && let Head::Attached { reference, .. } = target.head(deadline)?
            && names.contains(&reference)
        {
            return Err(refused(format!(
                "{} in {path} has {reference} as its destination. Finish or abort it before changing that branch.",
                refs::capitalized(of.kind.operation().name()),
            )));
        }
        if let Some(of) = rebase::in_flight(&target, deadline.reads())?
            && names.iter().any(|name| name == of.branch.as_str())
        {
            return Err(refused(format!(
                "A rebase in {path} is rebasing {}. Continue or abort it before changing that branch.",
                of.branch.as_str()
            )));
        }
    }
    Ok(())
}

pub(crate) fn admit_step(
    opened: &Repo,
    applied: &super::Applied,
    change: &Change,
    deadline: WriteDeadline,
) -> Result<(), RepositoryError> {
    if let Change::Branch(branch) = change {
        guard_refs(opened, &branch.references(), deadline)?;
    }
    if change.repository_wide() {
        return Ok(());
    }
    let target = opened.worktree(&applied.root, deadline.reads())?;
    if target.root != opened.root && journal(&target, deadline)?.is_some() {
        let holder = match replay::in_flight(&target, deadline.reads())? {
            Some(of) => format!("{} in progress", of.kind.operation().name()),
            None if rebase::in_flight(&target, deadline.reads())?.is_some() => {
                "a rebase in progress".to_owned()
            }
            None => "an active merge".to_owned(),
        };
        return Err(refused(format!(
            "This history entry changes a worktree with {holder}. Use that worktree's resolution Undo until Finish or Abort.",
        )));
    }
    admit(&target, &applied.operation, deadline)?;
    Ok(())
}
