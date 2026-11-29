use super::{IndexChange, IndexEntry, Rows, at, mark, nul_separated, read, respelled};
use crate::write::{
    Change, Expect, Repo, files,
    partial::{Action, Part},
    txn::Txn,
};
use crate::{
    ChangeStatus, ErrorKind, IndexObject, MoveSide, Moved, RepositoryError, Sides, Stages,
    StaleReason, StatusEntry,
    git::{self, WriteDeadline},
    status,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Debug, Clone, Copy)]
pub(super) enum Scope<'p> {
    Paths,
    Part(&'p str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Seen {
    Absent,
    IntentToAdd,
    /// Status shows an intent-to-add file deleted from disk as `.D` with the
    /// empty blob, so this ignores the intent-to-add flag.
    Staged(IndexObject),
    Conflict(Stages),
}

impl Seen {
    pub(super) fn matches(&self, fresh: &[IndexEntry]) -> bool {
        let object = |entry: &IndexEntry| IndexObject {
            mode: entry.mode,
            oid: entry.oid.clone(),
        };
        match (self, fresh) {
            (Self::Absent, []) => true,
            (Self::IntentToAdd, [entry]) => entry.stage == 0 && entry.intent_to_add,
            (Self::Staged(seen), [entry]) => entry.stage == 0 && object(entry) == *seen,
            (Self::Conflict(stages), entries) => {
                let at = |stage| {
                    entries
                        .iter()
                        .find(|entry| entry.stage == stage)
                        .map(object)
                };
                entries.iter().all(|entry| entry.stage != 0)
                    && at(1) == stages.base
                    && at(2) == stages.ours
                    && at(3) == stages.theirs
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::write) enum Command {
    Stage,
    Unstage,
}

impl Command {
    const fn verb(self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::Unstage => "unstage",
        }
    }

    /// `reset` is the one unstage command that works on a born and an unborn
    /// HEAD: `restore --staged` cannot resolve an unborn HEAD, and `rm
    /// --cached` refuses a file staged and then edited before the first
    /// commit.
    const fn args(self) -> &'static [&'static str] {
        match self {
            Self::Stage => &[
                "--literal-pathspecs",
                "add",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            Self::Unstage => &[
                "--literal-pathspecs",
                "reset",
                "-q",
                "--no-refresh",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
        }
    }
}

struct Plan {
    touched: BTreeSet<String>,
    claims: BTreeMap<String, Seen>,
}

impl Plan {
    fn new(command: Command, entries: &[StatusEntry]) -> Result<Self, RepositoryError> {
        if entries.is_empty() {
            return Err(RepositoryError::new(
                ErrorKind::UnchangedPath,
                "Choose at least one file.",
            ));
        }
        let mut plan = Self {
            touched: BTreeSet::new(),
            claims: BTreeMap::new(),
        };
        for entry in entries {
            for (path, seen) in claims(entry) {
                checked(path, command)?;
                if plan.claims.insert(path.to_owned(), seen).is_some() {
                    return Err(RepositoryError::new(
                        ErrorKind::UnsupportedPath,
                        format!("{path} is listed twice. Refresh the worktree status."),
                    ));
                }
            }
            plan.touched
                .extend(touched(command, entry)?.into_iter().map(str::to_owned));
        }
        Ok(plan)
    }
}

fn checked(path: &str, command: Command) -> Result<(), RepositoryError> {
    status::check(path)?;
    if path.contains('\0') {
        return Err(RepositoryError::new(
            ErrorKind::UnsupportedPath,
            format!(
                "L1 Git cannot {} a file name that holds a NUL byte.",
                command.verb()
            ),
        ));
    }
    if command == Command::Stage && path.ends_with('/') {
        return Err(RepositoryError::new(
            ErrorKind::UnsupportedPath,
            format!(
                "L1 Git does not stage the nested repository {path}. Add it as a submodule with Git."
            ),
        ));
    }
    Ok(())
}

fn claims(entry: &StatusEntry) -> Vec<(&str, Seen)> {
    match entry {
        StatusEntry::Ordinary {
            path,
            index: Some(object),
            ..
        } => vec![(path, Seen::Staged(object.clone()))],
        StatusEntry::Ordinary {
            path,
            index: None,
            sides: Sides::Unstaged {
                unstaged: ChangeStatus::Added,
            },
            ..
        } => vec![(path, Seen::IntentToAdd)],
        StatusEntry::Ordinary {
            path, index: None, ..
        }
        | StatusEntry::Untracked { path } => vec![(path, Seen::Absent)],
        StatusEntry::Renamed {
            path,
            original,
            how,
            side: MoveSide::Staged { index, .. },
            ..
        } => {
            let mut claims = vec![(path.as_str(), Seen::Staged(index.clone()))];
            if *how == Moved::Renamed {
                claims.push((original, Seen::Absent));
            }
            claims
        }
        StatusEntry::Renamed {
            path,
            original,
            side: MoveSide::Unstaged { original: object },
            ..
        } => vec![
            (path, Seen::IntentToAdd),
            (original, Seen::Staged(object.clone())),
        ],
        StatusEntry::Unmerged { path, stages, .. } => {
            vec![(path, Seen::Conflict(stages.clone()))]
        }
    }
}

/// A staged rename's original is gone from disk and index, so `git add`
/// would refuse it, and only unstaging names it.
fn touched(command: Command, entry: &StatusEntry) -> Result<Vec<&str>, RepositoryError> {
    let nothing = |path: &str| {
        Err(RepositoryError::new(
            ErrorKind::UnchangedPath,
            format!(
                "{path} has nothing to {}. Refresh the worktree status.",
                command.verb()
            ),
        ))
    };
    match (command, entry) {
        (
            Command::Stage,
            StatusEntry::Ordinary {
                path,
                sides: Sides::Unstaged { .. } | Sides::Both { .. },
                ..
            }
            | StatusEntry::Renamed {
                path,
                side: MoveSide::Staged {
                    unstaged: Some(_), ..
                },
                ..
            }
            | StatusEntry::Renamed {
                path,
                how: Moved::Copied,
                side: MoveSide::Unstaged { .. },
                ..
            }
            | StatusEntry::Unmerged { path, .. }
            | StatusEntry::Untracked { path },
        ) => Ok(vec![path]),
        (
            Command::Stage,
            StatusEntry::Renamed {
                path,
                original,
                how: Moved::Renamed,
                side: MoveSide::Unstaged { .. },
                ..
            },
        )
        | (
            Command::Unstage,
            StatusEntry::Renamed {
                path,
                original,
                how: Moved::Renamed,
                side: MoveSide::Staged { .. },
                ..
            },
        ) => Ok(vec![path, original]),
        (
            Command::Unstage,
            StatusEntry::Ordinary {
                path,
                sides: Sides::Staged { .. } | Sides::Both { .. },
                ..
            }
            | StatusEntry::Renamed {
                path,
                how: Moved::Copied,
                side: MoveSide::Staged { .. },
                ..
            },
        ) => Ok(vec![path]),
        (Command::Unstage, StatusEntry::Unmerged { path, .. }) => Err(RepositoryError::new(
            ErrorKind::UnsupportedPath,
            format!(
                "{path} has a conflict. Unstaging it would silently keep HEAD's version. Stage it to mark it resolved, or resolve it with Git."
            ),
        )),
        (
            Command::Stage,
            StatusEntry::Ordinary { path, .. } | StatusEntry::Renamed { path, .. },
        )
        | (
            Command::Unstage,
            StatusEntry::Ordinary { path, .. }
            | StatusEntry::Renamed { path, .. }
            | StatusEntry::Untracked { path },
        ) => nothing(path),
    }
}

pub(in crate::write) fn edit<'r>(
    repo: &'r Repo,
    deadline: WriteDeadline,
    expect: &Expect,
    command: Command,
    entries: &[StatusEntry],
) -> Result<(Txn<'r>, Change), RepositoryError> {
    let plan = Plan::new(command, entries)?;
    let claimed = plan.claims.keys().map(String::as_str).collect();
    guarded(
        repo,
        deadline,
        expect,
        command.verb(),
        Scope::Paths,
        &claimed,
        |txn, before| {
            for (path, seen) in &plan.claims {
                if shows_non_utf8(&repo.root, before, path) {
                    return Err(not_utf8(command, path));
                }
                if !seen.matches(at(before, path)) {
                    return Err(files::changed(path));
                }
            }
            txn.git(command.args())
                .input(nul_separated(plan.touched.iter().map(String::as_str)))
                .run(deadline)?
                .succeeded()?;
            Ok(())
        },
    )
}

/// `git apply` writes the entry anew, which drops skip-worktree and
/// assume-unchanged. Skip-worktree comes back, and assume-unchanged stays
/// dropped, as `git reset` drops it.
pub(in crate::write) fn edit_part<'r>(
    repo: &'r Repo,
    deadline: WriteDeadline,
    expect: &Expect,
    part: &Part<'_>,
) -> Result<(Txn<'r>, Change), RepositoryError> {
    let (path, action) = (part.path(), part.action());
    guarded(
        repo,
        deadline,
        expect,
        action.verb(),
        Scope::Part(path),
        &BTreeSet::from([path]),
        |txn, before| {
            let had = at(before, path);
            if action == Action::Stage && had.is_empty() {
                one_spelling(txn, before, path)?;
            }
            let prepared = part.read(txn)?;
            txn.git(action.apply().args())
                .input(prepared.picked)
                .run(deadline)?
                .succeeded()?;
            if had.iter().any(|entry| entry.skip_worktree) && listed(txn, path)? {
                mark(txn, &[(path, had)], "--skip-worktree", |entry| {
                    entry.skip_worktree
                })?;
            }
            Ok(())
        },
    )
}

/// With `core.ignorecase`, `git add` files a new path under the folder
/// spelling the index already uses, and `git apply` does not, so a stage
/// that creates an entry could leave two spellings of one folder.
fn one_spelling(txn: &Txn<'_>, before: &Rows, path: &str) -> Result<(), RepositoryError> {
    let Some(spelled) = folder_spelled_otherwise(before, path) else {
        return Ok(());
    };
    if !git::config_flag(
        &txn.repo().root,
        "core.ignorecase",
        false,
        txn.deadline().reads(),
    )? {
        return Ok(());
    }
    Err(RepositoryError::new(
        ErrorKind::UnsupportedPath,
        format!(
            "This repository ignores case and its index spells the folder of {path} as {spelled}, so staging part of it would leave two spellings of that folder. Rename the folder on disk to match, or stage the whole file."
        ),
    ))
}

fn folder_spelled_otherwise(rows: &Rows, path: &str) -> Option<String> {
    let (folder, _) = path.rsplit_once('/')?;
    let ours: Vec<&str> = folder.split('/').collect();
    rows.keys()
        .filter_map(|key| str::from_utf8(key).ok())
        .find_map(|other| {
            let (folder, _) = other.rsplit_once('/')?;
            let theirs: Vec<&str> = folder.split('/').collect();
            let same = ours
                .iter()
                .zip(&theirs)
                .take_while(|(ours, theirs)| ours.eq_ignore_ascii_case(theirs))
                .count();
            (ours[..same] != theirs[..same]).then(|| theirs[..same].join("/"))
        })
}

fn listed(txn: &Txn<'_>, path: &str) -> Result<bool, RepositoryError> {
    Ok(!txn
        .git(&["--literal-pathspecs", "ls-files", "-z", "--", path])
        .run(txn.deadline())?
        .succeeded()?
        .is_empty())
}

fn guarded<'r>(
    repo: &'r Repo,
    deadline: WriteDeadline,
    expect: &Expect,
    verb: &str,
    scope: Scope<'_>,
    claimed: &BTreeSet<&str>,
    run: impl FnOnce(&Txn<'r>, &Rows) -> Result<(), RepositoryError>,
) -> Result<(Txn<'r>, Change), RepositoryError> {
    let txn = Txn::begin(repo, deadline)?;
    let head = repo.head_as_seen(expect, deadline)?;
    let before = read(&txn)?;
    run(&txn, &before)?;
    let after = read(&txn)?;
    let change = IndexChange::between(head, &before, &after, verb, scope, claimed)?;
    Ok((txn, Change::Index(change)))
}

pub(super) fn not_chosen(
    verb: &str,
    scope: Scope<'_>,
    claimed: &BTreeSet<&str>,
    unchosen: Vec<String>,
) -> RepositoryError {
    for path in &unchosen {
        if let Some(chosen) = respelled(claimed.iter().copied(), path) {
            return RepositoryError::new(
                ErrorKind::UnsupportedPath,
                format!(
                    "Git would {verb} {chosen} as {path}, because this repository ignores case and its index already spells the name that way. Rename it on disk to match, or {verb} it with Git."
                ),
            );
        }
    }
    let listed = unchosen.join(", ");
    let message = match scope {
        Scope::Paths => format!(
            "Git would also {verb} paths you did not choose: {listed}. Refresh, choose them too, and try again."
        ),
        Scope::Part(path) => format!(
            "Git would also {verb} {listed} along with part of {path}, so L1 Git changed nothing. Refresh and try again, or {verb} {path} with Git."
        ),
    };
    RepositoryError::stale(StaleReason::PathNotChosen { paths: unchosen }, message)
}

fn not_utf8(command: Command, path: &str) -> RepositoryError {
    let verb = command.verb();
    RepositoryError::new(
        ErrorKind::UnsupportedPath,
        format!(
            "{path} reads the same as a file name that is not valid UTF-8, which L1 Git cannot {verb}. Rename that file, or {verb} it with Git."
        ),
    )
}

fn shows_non_utf8(root: &Path, index: &Rows, path: &str) -> bool {
    path.contains(char::REPLACEMENT_CHARACTER)
        && (index.keys().any(|key| reads_as(key, path)) || on_disk_as(root, path))
}

fn reads_as(bytes: &[u8], name: &str) -> bool {
    str::from_utf8(bytes).is_err() && String::from_utf8_lossy(bytes) == name
}

fn on_disk_as(root: &Path, path: &str) -> bool {
    let mut reached = vec![(root.to_path_buf(), false)];
    for name in path.split('/') {
        let mut next = Vec::new();
        for (folder, through_non_utf8) in reached {
            if name.contains(char::REPLACEMENT_CHARACTER) {
                next.extend(
                    fs::read_dir(&folder)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|entry| reads_as(entry.file_name().as_encoded_bytes(), name))
                        .map(|entry| (entry.path(), true)),
                );
            }
            let exact = folder.join(name);
            if fs::symlink_metadata(&exact).is_ok() {
                next.push((exact, through_non_utf8));
            }
        }
        reached = next;
    }
    reached
        .iter()
        .any(|(_, through_non_utf8)| *through_non_utf8)
}
