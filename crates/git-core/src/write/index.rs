use super::{Direction, Repo, Restored, store, txn::Txn};
use crate::{
    ErrorKind, Head, IndexObject, Mode, Oid, RepositoryError, StaleReason,
    git::{self, Write, WriteDeadline},
    status,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

mod edit;

pub(super) use edit::{Command, edit, edit_part};
use edit::{Scope, not_chosen};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct IndexEntry {
    pub(super) mode: Mode,
    pub(super) oid: Oid,
    pub(super) stage: u8,
    pub(super) intent_to_add: bool,
    pub(super) skip_worktree: bool,
    pub(super) assume_unchanged: bool,
}

const ASSUME_UNCHANGED: u32 = 0x8000;
const INTENT_TO_ADD: u32 = 0x2000_0000;
const SKIP_WORKTREE: u32 = 0x4000_0000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PathChange {
    path: String,
    before: Vec<IndexEntry>,
    after: Vec<IndexEntry>,
}

impl PathChange {
    fn source_and_target(&self, direction: Direction) -> (&[IndexEntry], &[IndexEntry]) {
        match direction {
            Direction::Undo => (&self.after, &self.before),
            Direction::Redo => (&self.before, &self.after),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct IndexChange {
    head: Head,
    paths: Vec<PathChange>,
}

impl IndexChange {
    fn between(
        head: Head,
        before: &Rows,
        after: &Rows,
        verb: &str,
        scope: Scope<'_>,
        claimed: &BTreeSet<&str>,
    ) -> Result<Self, RepositoryError> {
        let unchosen = unnamed(&differences(before, after), |path| claimed.contains(path));
        if !unchosen.is_empty() {
            return Err(not_chosen(verb, scope, claimed, unchosen));
        }
        let paths: Vec<PathChange> = claimed
            .iter()
            .filter(|path| at(before, path) != at(after, path))
            .map(|path| PathChange {
                path: (*path).to_owned(),
                before: at(before, path).to_vec(),
                after: at(after, path).to_vec(),
            })
            .collect();
        if paths.is_empty() {
            return Err(RepositoryError::new(
                ErrorKind::UnchangedPath,
                "Git made no change to the index. Refresh the worktree status.",
            ));
        }
        Ok(Self { head, paths })
    }

    pub(super) fn objects(&self) -> Vec<Oid> {
        let objects: BTreeSet<&Oid> = self
            .paths
            .iter()
            .flat_map(|path| path.before.iter().chain(&path.after))
            .filter_map(stored)
            .collect();
        objects.into_iter().cloned().collect()
    }

    pub(super) fn touches_skip_worktree(&self) -> bool {
        self.paths
            .iter()
            .flat_map(|path| path.before.iter().chain(&path.after))
            .any(|entry| entry.skip_worktree)
    }

    pub(super) fn empty(head: Head) -> Self {
        Self {
            head,
            paths: Vec::new(),
        }
    }

    /// Every path whose rows differ. An empty result is a real change record:
    /// undo still compares `head`. A name that is not UTF-8 is refused.
    pub(super) fn differing(
        head: Head,
        before: &Rows,
        after: &Rows,
    ) -> Result<Self, RepositoryError> {
        let mut paths = Vec::new();
        for path in differences(before, after) {
            let Some(path) = str::from_utf8(path).ok() else {
                return Err(RepositoryError::new(
                    ErrorKind::UnsupportedPath,
                    "A file name that is not valid UTF-8 changed, which L1 Git cannot stash. Rename that file, or stash it with Git.",
                ));
            };
            paths.push(PathChange {
                path: path.to_owned(),
                before: at(before, path).to_vec(),
                after: at(after, path).to_vec(),
            });
        }
        Ok(Self { head, paths })
    }

    pub(super) fn head(&self) -> Head {
        self.head.clone()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub(super) fn path_names(&self) -> impl Iterator<Item = &str> {
        self.paths.iter().map(|path| path.path.as_str())
    }
}

/// The object an entry names, unless the repository never needs it from the
/// store: an intent-to-add entry names the empty blob, which Git may never
/// have written, and a submodule entry names a commit in another repository.
fn stored(entry: &IndexEntry) -> Option<&Oid> {
    (!entry.intent_to_add && entry.mode != Mode::Submodule).then_some(&entry.oid)
}

/// With `core.ignorecase`, Git adds a path under the spelling the index
/// already uses for its folder, so that path differs from a named one only
/// in case.
fn respelled<'p>(named: impl IntoIterator<Item = &'p str>, path: &str) -> Option<&'p str> {
    named
        .into_iter()
        .find(|named| *named != path && named.eq_ignore_ascii_case(path))
}

pub(super) fn restore(
    txn: &Txn<'_>,
    entry: &store::EntryObjects,
    change: &IndexChange,
    direction: Direction,
) -> Result<Restored, RepositoryError> {
    if txn.repo().head(txn.deadline())? != change.head {
        return Err(RepositoryError::stale(
            StaleReason::HeadMoved,
            "HEAD moved after this change, so L1 Git cannot undo or redo it exactly. Refresh.",
        ));
    }
    let current = read(txn)?;
    let changed_since = |path: &str| {
        RepositoryError::stale(
            StaleReason::PathChanged,
            format!(
                "{path} changed after this change, so L1 Git cannot undo or redo it without losing that edit. Refresh."
            ),
        )
    };
    let mut pending = Vec::new();
    for path in &change.paths {
        let (from, to) = path.source_and_target(direction);
        let now = at(&current, &path.path);
        if now == to {
            continue;
        }
        if now != from {
            return Err(changed_since(&path.path));
        }
        pending.push((path.path.as_str(), to));
    }
    if pending.is_empty() {
        return Ok(Restored::AlreadyThere);
    }
    let objects: Vec<Oid> = pending
        .iter()
        .flat_map(|(_, to)| to.iter().filter_map(stored))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .cloned()
        .collect();
    entry.bring_back(txn, &store::Objects::exact(objects))?;
    put(txn, &pending)?;
    let written = read(txn)?;
    let mut expected = current;
    for (path, to) in &pending {
        if to.is_empty() {
            expected.remove(path.as_bytes());
        } else {
            expected.insert(path.as_bytes().to_vec(), to.to_vec());
        }
    }
    let differ = differences(&expected, &written);
    let recorded = || change.paths.iter().map(|recorded| recorded.path.as_str());
    if let Some(path) = unnamed(&differ, |path| recorded().any(|recorded| recorded == path)).first()
    {
        if let Some(named) = respelled(recorded(), path) {
            return Err(RepositoryError::stale(
                StaleReason::PathChanged,
                format!(
                    "Git would put {named} back as {path}, because this repository ignores case and its index now spells the name that way, so L1 Git left the index unchanged."
                ),
            ));
        }
        return Err(changed_since(path));
    }
    if let Some(path) = differ.first() {
        let path = git::text(path);
        return Err(RepositoryError::stale(
            StaleReason::PathChanged,
            format!(
                "{path} did not come back exactly, so L1 Git left the index unchanged. Refresh."
            ),
        ));
    }
    Ok(Restored::Staged)
}

pub(super) fn landed(
    repo: &Repo,
    change: &IndexChange,
    deadline: WriteDeadline,
) -> Result<bool, RepositoryError> {
    if repo.head(deadline)? != change.head {
        return Ok(false);
    }
    let rows = parse_debug(&git::read(&repo.root, &LS_FILES, deadline.reads())?)?;
    Ok(change
        .paths
        .iter()
        .all(|path| at(&rows, &path.path) == path.after))
}

pub(super) type Rows = BTreeMap<Vec<u8>, Vec<IndexEntry>>;

const LS_FILES: [&str; 4] = ["ls-files", "--stage", "--debug", "-z"];

pub(super) fn at<'r>(rows: &'r Rows, path: &str) -> &'r [IndexEntry] {
    rows.get(path.as_bytes()).map_or(&[], Vec::as_slice)
}

fn differences<'r>(before: &'r Rows, after: &'r Rows) -> Vec<&'r [u8]> {
    let (mut old, mut new) = (before.iter().peekable(), after.iter().peekable());
    let mut changed = Vec::new();
    loop {
        let order = match (old.peek(), new.peek()) {
            (None, None) => return changed,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some((was, _)), Some((is, _))) => was.cmp(is),
        };
        match order {
            Ordering::Less => changed.extend(old.next().map(|(path, _)| path.as_slice())),
            Ordering::Greater => changed.extend(new.next().map(|(path, _)| path.as_slice())),
            Ordering::Equal => {
                if let (Some((path, was)), Some((_, is))) = (old.next(), new.next())
                    && was != is
                {
                    changed.push(path.as_slice());
                }
            }
        }
    }
}

fn unnamed(changed: &[&[u8]], named: impl Fn(&str) -> bool) -> Vec<String> {
    changed
        .iter()
        .filter(|path| !str::from_utf8(path).is_ok_and(&named))
        .map(|path| git::text(path))
        .collect()
}

pub(super) fn nul_separated<'p>(paths: impl IntoIterator<Item = &'p str>) -> Vec<u8> {
    paths
        .into_iter()
        .flat_map(|path| path.bytes().chain([0]))
        .collect()
}

pub(super) fn read(txn: &Txn<'_>) -> Result<Rows, RepositoryError> {
    parse_debug(
        &txn.git(&LS_FILES)
            .uncapped()
            .run(txn.deadline())?
            .succeeded()?,
    )
}

pub(super) fn read_worktree(
    root: &Path,
    deadline: crate::git::Deadline,
) -> Result<(Rows, Vec<u8>), RepositoryError> {
    let raw = git::read(root, &LS_FILES, deadline)?;
    Ok((parse_debug(&raw)?, raw))
}

pub(super) fn stored_blobs(rows: &Rows) -> Vec<Oid> {
    let objects: BTreeSet<Oid> = rows
        .values()
        .flat_map(|entries| entries.iter().filter_map(stored))
        .cloned()
        .collect();
    objects.into_iter().collect()
}

pub(super) fn stored_blobs_of(rows: &Rows, paths: &[String]) -> Vec<Oid> {
    let objects: BTreeSet<Oid> = paths
        .iter()
        .flat_map(|path| at(rows, path).iter().filter_map(stored))
        .cloned()
        .collect();
    objects.into_iter().collect()
}

pub(super) fn put(txn: &Txn<'_>, targets: &[(&str, &[IndexEntry])]) -> Result<(), RepositoryError> {
    let null_oid = &txn.repo().null_oid;
    let mut info = Vec::new();
    for (path, _) in targets {
        info.extend(format!("0 {null_oid}\t{path}\0").bytes());
    }
    for (path, entries) in targets {
        for entry in entries.iter().filter(|entry| !entry.intent_to_add) {
            info.extend(
                format!(
                    "{} {} {}\t{path}\0",
                    entry.mode.octal(),
                    entry.oid.as_str(),
                    entry.stage
                )
                .bytes(),
            );
        }
    }
    txn.git(&[
        "-c",
        "core.ignoreStat=false",
        "update-index",
        "-z",
        "--index-info",
    ])
    .input(info)
    .run(txn.deadline())?
    .succeeded()?;
    let intent: Vec<(&str, Mode)> = targets
        .iter()
        .filter_map(|(path, entries)| {
            let entry = entries.iter().find(|entry| entry.intent_to_add)?;
            Some((*path, entry.mode))
        })
        .collect();
    if !intent.is_empty() {
        add_intent(txn, &intent)?;
    }
    mark(txn, targets, "--skip-worktree", |entry| entry.skip_worktree)?;
    mark(txn, targets, "--assume-unchanged", |entry| {
        entry.assume_unchanged
    })
}

fn mark(
    txn: &Txn<'_>,
    targets: &[(&str, &[IndexEntry])],
    flag: &str,
    marked: impl Fn(&IndexEntry) -> bool,
) -> Result<(), RepositoryError> {
    let paths = nul_separated(
        targets
            .iter()
            .filter(|(_, entries)| entries.iter().any(&marked))
            .map(|(path, _)| *path),
    );
    if !paths.is_empty() {
        txn.git(&["update-index", "-z", flag, "--stdin"])
            .input(paths)
            .run(txn.deadline())?
            .succeeded()?;
    }
    Ok(())
}

/// `git add -N` needs a file at the path, which may be gone from the
/// worktree.
fn add_intent(txn: &Txn<'_>, targets: &[(&str, Mode)]) -> Result<(), RepositoryError> {
    let tree = txn.scratch("intent");
    let _ = fs::remove_dir_all(&tree);
    let result = placeholders(&tree, targets).and_then(|()| {
        let git_dir = format!("--git-dir={}", txn.repo().git_dir.display());
        let work_tree = format!("--work-tree={}", tree.display());
        Write::new(
            txn,
            &tree,
            &[
                &git_dir,
                &work_tree,
                "-c",
                "core.fsmonitor=false",
                "--literal-pathspecs",
                "add",
                "--intent-to-add",
                "--force",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
        )
        .input(nul_separated(targets.iter().map(|(path, _)| *path)))
        .run(txn.deadline())?
        .succeeded()
        .map(drop)
    });
    let _ = fs::remove_dir_all(&tree);
    result
}

fn placeholders(tree: &Path, targets: &[(&str, Mode)]) -> Result<(), RepositoryError> {
    let failed = |error: io::Error| {
        RepositoryError::new(
            ErrorKind::GitFailed,
            format!("L1 Git could not prepare an intent-to-add entry: {error}"),
        )
    };
    for (path, mode) in targets {
        let file = tree.join(path);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(failed)?;
        }
        placeholder(&file, *mode).map_err(failed)?;
    }
    Ok(())
}

#[cfg(unix)]
fn placeholder(file: &Path, mode: Mode) -> io::Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    match mode {
        Mode::Symlink => symlink("placeholder", file),
        Mode::Executable => {
            fs::write(file, b"")?;
            fs::set_permissions(file, fs::Permissions::from_mode(0o755))
        }
        Mode::File | Mode::Submodule => fs::write(file, b""),
    }
}

#[cfg(not(unix))]
fn placeholder(file: &Path, _mode: Mode) -> io::Result<()> {
    fs::write(file, b"")
}

/// Parses `ls-files --stage --debug -z`. Each entry line,
/// `<mode> <oid> <stage>\t<path>`, ends in NUL, and its debug lines follow,
/// each starting with two spaces and ending in a newline, the last holding
/// `flags: <hex>`. A path can hold a newline, so only lines that start with
/// two spaces are debug lines.
pub(super) fn parse_debug(output: &[u8]) -> Result<Rows, RepositoryError> {
    let mut paths: Vec<(Vec<u8>, Vec<IndexEntry>)> = Vec::new();
    let mut open: Option<(&[u8], Mode, Oid, u8)> = None;
    for mut piece in output.split(|byte| *byte == 0) {
        let mut flags = None;
        while let Some(rest) = piece.strip_prefix(b"  ") {
            let end = rest
                .iter()
                .position(|byte| *byte == b'\n')
                .ok_or_else(git::malformed)?;
            if let Some(at) = rest[..end]
                .windows(7)
                .position(|window| window == b"flags: ")
            {
                let hex = str::from_utf8(&rest[at + 7..end]).map_err(|_| git::malformed())?;
                flags = Some(u32::from_str_radix(hex.trim(), 16).map_err(|_| git::malformed())?);
            }
            piece = &rest[end + 1..];
        }
        if let Some(flags) = flags {
            let (path, mode, oid, stage) = open.take().ok_or_else(git::malformed)?;
            let entry = IndexEntry {
                mode,
                oid,
                stage,
                intent_to_add: flags & INTENT_TO_ADD != 0,
                skip_worktree: flags & SKIP_WORKTREE != 0,
                assume_unchanged: flags & ASSUME_UNCHANGED != 0,
            };
            match paths.last_mut() {
                Some((last, entries)) if last.as_slice() == path => entries.push(entry),
                _ => paths.push((path.to_vec(), vec![entry])),
            }
        }
        if piece.is_empty() {
            continue;
        }
        if open.is_some() {
            return Err(git::malformed());
        }
        let tab = piece
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(git::malformed)?;
        let mut fields = piece[..tab].split(|byte| *byte == b' ');
        let (Some(mode), Some(oid), Some(stage), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(git::malformed());
        };
        let IndexObject { mode, oid } =
            status::index_object(mode, oid)?.ok_or_else(git::malformed)?;
        let stage = match stage {
            [digit @ b'0'..=b'3'] => digit - b'0',
            _ => return Err(git::malformed()),
        };
        open = Some((&piece[tab + 1..], mode, oid, stage));
    }
    if open.is_some() {
        return Err(git::malformed());
    }
    let count = paths.len();
    let rows: Rows = paths.into_iter().collect();
    if rows.len() != count {
        return Err(git::malformed());
    }
    Ok(rows)
}

#[cfg(test)]
mod tests;
