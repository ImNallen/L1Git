use super::{
    MergeContext, MergePlan, MergePrediction, MergeReview, MergeSelection, MergeSource,
    MergeTracking,
    preflight::{ancestor, config, refused},
};
use crate::{
    BranchRef, Head, Oid, RepositoryError,
    git::{self, WriteDeadline},
    write::{BranchTip, Repo, commit, replay},
};
use std::collections::BTreeSet;

pub(super) fn review(
    repo: &Repo,
    selection: &MergeSelection,
    deadline: WriteDeadline,
) -> Result<MergeReview, RepositoryError> {
    let Head::Attached { reference, oid } = repo.head(deadline)? else {
        return Err(refused(
            "Merge needs a checked-out local branch with an existing commit.",
        ));
    };
    let branch = BranchRef::try_from(reference).map_err(|_| git::malformed())?;
    let (source_ref, context) = match selection {
        MergeSelection::Branch { reference } => (reference.clone(), MergeContext::Branch),
        MergeSelection::Upstream => {
            let one = |values: Vec<String>| match values.as_slice() {
                [value] => Ok(value.clone()),
                _ => Err(refused(
                    "Configure exactly one upstream for this branch before merging.",
                )),
            };
            let remote = one(config(
                repo,
                &format!("branch.{}.remote", branch.name()),
                deadline,
            )?)?;
            let merge = one(config(
                repo,
                &format!("branch.{}.merge", branch.name()),
                deadline,
            )?)?;
            let fetch = if remote == "." {
                Vec::new()
            } else {
                config(repo, &format!("remote.{remote}.fetch"), deadline)?
            };
            let source_ref = git::line(&git::read(
                &repo.root,
                &["for-each-ref", "--format=%(upstream)", branch.as_str()],
                deadline.reads(),
            )?);
            if !source_ref.starts_with("refs/") || source_ref.contains('\n') {
                return Err(refused(
                    "The configured upstream is missing. Fetch explicitly, then review again.",
                ));
            }
            (
                source_ref,
                MergeContext::Upstream {
                    tracking: MergeTracking {
                        remote,
                        merge,
                        fetch,
                    },
                },
            )
        }
    };
    if !(source_ref.starts_with("refs/heads/") || source_ref.starts_with("refs/remotes/")) {
        return Err(refused(
            "Select an existing local or remote branch using its full ref name.",
        ));
    }
    if !exact_branch(repo, &source_ref, deadline)? {
        return Err(refused(
            "Select an exact existing branch ref. Symbolic aliases, tags, and revision expressions cannot be merged.",
        ));
    }
    let source = commit::resolve(repo, deadline, &source_ref)?.ok_or_else(|| {
        refused("The upstream commit is missing. Fetch explicitly, then review again.")
    })?;
    let destination = Oid::try_from(oid).map_err(|_| git::malformed())?;
    let (plan, prediction) = if ancestor(repo, &source, &destination, deadline)? {
        (MergePlan::UpToDate, None)
    } else if ancestor(repo, &destination, &source, deadline)? {
        (MergePlan::FastForward, None)
    } else {
        let common = git::run(
            &repo.root,
            &["merge-base", destination.as_str(), source.as_str()],
            deadline.reads(),
        )?;
        match common.status.code() {
            Some(0) => (
                MergePlan::MergeCommit,
                forecast(repo, &destination, &source, deadline)?,
            ),
            Some(1) => {
                return Err(refused(
                    "The selected branch and destination have unrelated histories. No merge was started.",
                ));
            }
            _ => return Err(git::malformed()),
        }
    };
    Ok(MergeReview {
        root: repo.root(),
        destination: BranchTip {
            reference: branch,
            oid: destination,
        },
        source: MergeSource {
            reference: source_ref,
            oid: source,
        },
        context,
        plan,
        prediction,
    })
}

/// `reference` is a local or remote-tracking branch, named in full, that points
/// straight at a commit: no symbolic alias, tag, or revision expression.
pub(in crate::write) fn exact_branch(
    repo: &Repo,
    reference: &str,
    deadline: WriteDeadline,
) -> Result<bool, RepositoryError> {
    if !(reference.starts_with("refs/heads/") || reference.starts_with("refs/remotes/")) {
        return Ok(false);
    }
    let direct = git::read(
        &repo.root,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(symref)%09%(objecttype)",
            reference,
        ],
        deadline.reads(),
    )?;
    let expected = format!("{reference}\t\tcommit");
    Ok(git::text(&direct).lines().any(|line| line == expected))
}

pub(super) fn forecast(
    repo: &Repo,
    destination: &Oid,
    source: &Oid,
    deadline: WriteDeadline,
) -> Result<Option<MergePrediction>, RepositoryError> {
    // No merge base, so `merge-tree` picks the bases as `git merge` does, even for a
    // criss-cross history.
    let Some(simulated) = replay::simulate(repo, None, destination, source.as_str(), deadline)?
    else {
        return Ok(None);
    };
    // `merge-tree` labels a path it moves aside with the commit it was given, and
    // `git merge` labels it `HEAD`.
    let ours = format!("~{}", destination.as_str());
    let mut paths = BTreeSet::new();
    for path in simulated.conflicted {
        let Some(stem) = path.strip_suffix(&ours) else {
            paths.insert(path);
            continue;
        };
        let name = format!("{stem}~HEAD");
        if taken(repo, destination, source, &name, deadline)? {
            return Ok(None);
        }
        paths.insert(name);
    }
    Ok(Some(if paths.is_empty() {
        MergePrediction::Clean
    } else {
        MergePrediction::Conflict {
            paths: paths.into_iter().collect(),
        }
    }))
}

/// `git merge` appends a numeric suffix to a moved-aside name that any side or merge
/// base tracks, and `merge-tree` checked a different name.
pub(super) fn taken(
    repo: &Repo,
    destination: &Oid,
    source: &Oid,
    name: &str,
    deadline: WriteDeadline,
) -> Result<bool, RepositoryError> {
    let bases = git::read(
        &repo.root,
        &["merge-base", "--all", destination.as_str(), source.as_str()],
        deadline.reads(),
    )?;
    let bases = git::text(&bases);
    for commit in [destination.as_str(), source.as_str()]
        .into_iter()
        .chain(bases.lines())
    {
        let tracked = git::read(
            &repo.root,
            &[
                "--literal-pathspecs",
                "ls-tree",
                "--name-only",
                "-z",
                commit,
                "--",
                name,
            ],
            deadline.reads(),
        )?;
        if !tracked.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}
