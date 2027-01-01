use super::{
    COMMIT_FORMAT, PATCH_LIMIT, head, non_utf8_path, parse_commits, root, unchanged_path, worktrees,
};
use crate::{
    Base, BaseDetail, ChangeStatus, ChangedFile, Commit, CommitDetail, Comparison, ErrorKind,
    FilePatch, LineStats, Oid, PatchContext, RepositoryError, Target, TargetDetail,
    git::{self, Deadline, LocalRead},
    status,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub const LINE_STATS_LIMIT: usize = 500;

fn read_commit(root: &Path, oid: &str, deadline: Deadline) -> Result<Commit, RepositoryError> {
    verify_commit(root, oid, deadline)?;
    let output = git::read(
        root,
        &["log", "-1", COMMIT_FORMAT, "-z", oid, "--"],
        deadline,
    )?;
    parse_commits(&output)?
        .into_iter()
        .next()
        .ok_or_else(git::malformed)
}

pub(crate) fn unavailable_commit() -> RepositoryError {
    RepositoryError::new(
        ErrorKind::InvalidOid,
        "This commit is no longer available. Refresh the repository.",
    )
}

pub(crate) fn verify_commit(
    root: &Path,
    oid: &str,
    deadline: Deadline,
) -> Result<(), RepositoryError> {
    if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(RepositoryError::new(
            ErrorKind::InvalidOid,
            "Choose a full commit ID from this repository's history.",
        ));
    }
    let verified = git::run(
        root,
        &["rev-parse", "--verify", &format!("{oid}^{{commit}}")],
        deadline,
    )?;
    if !verified.status.success() {
        return Err(unavailable_commit());
    }
    Ok(())
}

enum Ends {
    Trees { base: BaseDetail, target: Commit },
    Worktree { base: Commit, root: PathBuf },
}

/// `diff-tree` reads `--root` as the empty tree.
fn diff_from<'a>(base: &'a BaseDetail, target: &'a Commit) -> &'a str {
    match base {
        BaseDetail::Commit { commit } => &commit.oid,
        BaseDetail::FirstParent | BaseDetail::EmptyTree => {
            target.parents.first().map_or("--root", String::as_str)
        }
    }
}

fn ends(root: &Path, comparison: &Comparison, deadline: Deadline) -> Result<Ends, RepositoryError> {
    match (&comparison.base, &comparison.target) {
        (base, Target::Commit { oid }) => {
            let target = read_commit(root, oid, deadline)?;
            let base = match base {
                Base::FirstParent {} if target.parents.is_empty() => BaseDetail::EmptyTree,
                Base::FirstParent {} => BaseDetail::FirstParent,
                Base::Commit { oid } => BaseDetail::Commit {
                    commit: read_commit(root, oid, deadline)?,
                },
            };
            Ok(Ends::Trees { base, target })
        }
        (Base::Commit { oid }, Target::Worktree { root: worktree }) => Ok(Ends::Worktree {
            base: read_commit(root, oid, deadline)?,
            root: worktree_root(root, worktree, deadline)?,
        }),
        (Base::FirstParent {}, Target::Worktree { .. }) => Err(RepositoryError::new(
            ErrorKind::InvalidOid,
            "Choose a commit to compare the working copy with.",
        )),
    }
}

fn worktree_root(
    root: &Path,
    worktree: &str,
    deadline: Deadline,
) -> Result<PathBuf, RepositoryError> {
    let missing = || {
        RepositoryError::new(
            ErrorKind::MissingPath,
            "This worktree is no longer listed. Refresh the repository.",
        )
    };
    let worktree = Path::new(worktree).canonicalize().map_err(|_| missing())?;
    worktrees(root, deadline)?
        .into_iter()
        .any(|listed| Path::new(&listed.root) == worktree)
        .then_some(worktree)
        .ok_or_else(missing)
}

pub fn commit_detail(path: &str, comparison: &Comparison) -> Result<CommitDetail, RepositoryError> {
    commit_detail_within(path, comparison, Deadline::of(LocalRead::CommitDetail))
}

pub(crate) fn commit_detail_within(
    path: &str,
    comparison: &Comparison,
    deadline: Deadline,
) -> Result<CommitDetail, RepositoryError> {
    let root = root(path, deadline)?;
    Ok(match ends(&root, comparison, deadline)? {
        Ends::Trees { base, target } => {
            let message = git::line(&git::read(
                &root,
                &[
                    "show",
                    "--no-patch",
                    "--no-renames",
                    "--format=%B",
                    &target.oid,
                    "--",
                ],
                deadline,
            )?);
            let output = git::read(
                &root,
                &[
                    "diff-tree",
                    "--no-commit-id",
                    "--name-status",
                    "-r",
                    "-z",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    diff_from(&base, &target),
                    &target.oid,
                    "--",
                ],
                deadline,
            )?;
            CommitDetail {
                base,
                files: name_status(&output)?,
                target: TargetDetail::Commit {
                    commit: target,
                    message,
                },
            }
        }
        Ends::Worktree { base, root } => CommitDetail {
            files: status::worktree_changes(&root, &base.oid, deadline)?,
            target: TargetDetail::Worktree {
                head: head(&root, deadline)?,
                root: root.to_string_lossy().into_owned(),
            },
            base: BaseDetail::Commit { commit: base },
        },
    })
}

pub(crate) fn name_status(output: &[u8]) -> Result<Vec<ChangedFile>, RepositoryError> {
    let mut files = Vec::new();
    if output.is_empty() {
        return Ok(files);
    }
    let fields: Vec<_> = output
        .strip_suffix(&[0])
        .unwrap_or(output)
        .split(|byte| *byte == 0)
        .collect();
    let mut records = fields.chunks_exact(2);
    for row in records.by_ref() {
        let [status, path] = row else {
            return Err(git::malformed());
        };
        files.push(ChangedFile {
            path: git::text(path),
            status: change_status(status)?,
        });
    }
    if !records.remainder().is_empty() {
        return Err(git::malformed());
    }
    Ok(files)
}

pub(crate) fn change_status(status: &[u8]) -> Result<ChangeStatus, RepositoryError> {
    Ok(match status {
        b"A" => ChangeStatus::Added,
        b"D" => ChangeStatus::Deleted,
        b"M" | b"U" => ChangeStatus::Modified,
        b"T" => ChangeStatus::TypeChanged,
        _ => return Err(git::malformed()),
    })
}

pub fn file_patch(
    path: &str,
    comparison: &Comparison,
    file: &str,
) -> Result<FilePatch, RepositoryError> {
    file_patch_within(
        path,
        comparison,
        file,
        PatchContext::Hunks,
        Deadline::of(LocalRead::FilePatch),
    )
}

pub(crate) fn file_patch_within(
    path: &str,
    comparison: &Comparison,
    file: &str,
    context: PatchContext,
    deadline: Deadline,
) -> Result<FilePatch, RepositoryError> {
    let root = root(path, deadline)?;
    let ends = ends(&root, comparison, deadline)?;
    if file.is_empty() {
        return Err(unchanged_path(comparison));
    }
    let (base, target) = match ends {
        Ends::Trees { base, target } => (base, target),
        Ends::Worktree { base, root } => {
            return status::worktree_file_patch(&root, &base.oid, file, context, deadline)?
                .ok_or_else(|| unchanged_path(comparison));
        }
    };
    let args = |format| {
        [
            "--literal-pathspecs",
            "diff-tree",
            "--no-commit-id",
            "-r",
            "-z",
            format,
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            diff_from(&base, &target),
            &target.oid,
            "--",
            file,
        ]
    };
    let numstat = git::read(&root, &args("--numstat"), deadline)?;
    let (added, deleted) = numstat
        .split(|byte| *byte == 0)
        .find_map(|record| {
            let mut fields = record.splitn(3, |byte| *byte == b'\t');
            match (fields.next(), fields.next(), fields.next()) {
                (Some(added), Some(deleted), Some(changed)) if changed == file.as_bytes() => {
                    Some((added, deleted))
                }
                _ => None,
            }
        })
        .ok_or_else(|| {
            if file.contains(char::REPLACEMENT_CHARACTER) {
                non_utf8_path()
            } else {
                unchanged_path(comparison)
            }
        })?;
    if added == b"-" && deleted == b"-" {
        return Ok(FilePatch::Binary);
    }
    Ok(
        match git::read_capped(&root, &args(context.patch_format()), PATCH_LIMIT, deadline)? {
            git::Capped::Within(patch) => text_patch(&patch),
            git::Capped::Over(bytes) => FilePatch::TooLarge { bytes },
        },
    )
}

pub(crate) fn text_patch(patch: &[u8]) -> FilePatch {
    FilePatch::Text {
        lossy: std::str::from_utf8(patch).is_err(),
        patch: git::text(patch),
    }
}

/// Counts each commit's changed lines against the same base as its detail.
/// Commits Git cannot read are left out instead of failing the whole batch.
pub fn line_stats(path: &str, oids: &[String]) -> Result<Vec<LineStats>, RepositoryError> {
    line_stats_within(path, oids, Deadline::of(LocalRead::LineStats))
}

pub(crate) fn line_stats_within(
    path: &str,
    oids: &[String],
    deadline: Deadline,
) -> Result<Vec<LineStats>, RepositoryError> {
    if oids.len() > LINE_STATS_LIMIT {
        return Err(RepositoryError::new(
            ErrorKind::InvalidOid,
            format!("Request line counts for at most {LINE_STATS_LIMIT} commits at once."),
        ));
    }
    for oid in oids {
        Oid::try_from(oid.clone())?;
    }
    let root = root(path, deadline)?;
    let output = git::read_with_input(
        &root,
        &[
            "diff-tree",
            "--stdin",
            "--always",
            "-r",
            "-z",
            "--numstat",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--root",
            "--diff-merges=first-parent",
        ],
        oids.iter()
            .flat_map(|oid| format!("{oid}\n").into_bytes())
            .collect(),
        deadline,
    )?;
    let lines = |count: &[u8]| match count {
        b"-" => Ok(0),
        count => std::str::from_utf8(count)
            .ok()
            .and_then(|count| count.parse::<u64>().ok())
            .ok_or_else(git::malformed),
    };
    let mut counts: HashMap<&[u8], (u64, u64)> = HashMap::new();
    let mut current = None;
    for field in output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
    {
        let mut columns = field.splitn(3, |byte| *byte == b'\t');
        match (columns.next(), columns.next(), columns.next()) {
            (Some(oid), None, None) => {
                counts.entry(oid).or_default();
                current = Some(oid);
            }
            (Some(added), Some(deleted), Some(_)) => {
                let total = current
                    .and_then(|oid| counts.get_mut(oid))
                    .ok_or_else(git::malformed)?;
                total.0 += lines(added)?;
                total.1 += lines(deleted)?;
            }
            _ => return Err(git::malformed()),
        }
    }
    Ok(oids
        .iter()
        .filter_map(|oid| {
            let &(added, deleted) = counts.get(oid.as_bytes())?;
            Some(LineStats {
                oid: oid.clone(),
                added,
                deleted,
            })
        })
        .collect())
}
