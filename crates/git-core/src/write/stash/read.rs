use super::Listed;
use crate::{
    Mode, Oid, RepositoryError,
    git::{self, Deadline},
};
use std::{collections::BTreeMap, fs, path::Path};

pub(super) struct Blob {
    pub(super) mode: Mode,
    pub(super) oid: Oid,
}

pub(super) fn read_list(root: &Path, reads: Deadline) -> Result<Vec<Listed>, RepositoryError> {
    let raw = git::read(root, &["stash", "list", "-z", "--format=%H%x1f%gs"], reads)?;
    let mut list = Vec::new();
    for record in raw.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let mut parts = record.splitn(2, |byte| *byte == 0x1f);
        let oid = parse_oid(&git::text(parts.next().ok_or_else(git::malformed)?))?;
        let subject = git::text(parts.next().unwrap_or(b""));
        list.push(Listed { oid, subject });
    }
    Ok(list)
}

pub(super) fn resolve(
    root: &Path,
    name: &str,
    reads: Deadline,
) -> Result<Option<Oid>, RepositoryError> {
    let ran = git::run(root, &["rev-parse", "--verify", "--quiet", name], reads)?;
    if !ran.status.success() {
        return Ok(None);
    }
    Ok(Some(parse_oid(&git::line(&ran.stdout))?))
}

pub(super) fn first_parent(
    root: &Path,
    oid: &Oid,
    reads: Deadline,
) -> Result<Oid, RepositoryError> {
    let spec = format!("{}^1", oid.as_str());
    let raw = git::read(root, &["rev-parse", "--verify", &spec], reads)?;
    parse_oid(&git::line(&raw))
}

pub(super) fn diff_names(
    root: &Path,
    from: &Oid,
    to: &Oid,
    reads: Deadline,
) -> Result<Vec<String>, RepositoryError> {
    let changes = name_status(
        root,
        &[
            "diff-tree",
            "-r",
            "--no-commit-id",
            "-z",
            "--name-status",
            "-M",
            from.as_str(),
            to.as_str(),
        ],
        reads,
    )?;
    Ok(changes.into_iter().flat_map(|(_, paths)| paths).collect())
}

pub(super) fn name_status(
    root: &Path,
    args: &[&str],
    reads: Deadline,
) -> Result<Vec<(u8, Vec<String>)>, RepositoryError> {
    parse_name_status(&git::read(root, args, reads)?)
}

fn parse_name_status(raw: &[u8]) -> Result<Vec<(u8, Vec<String>)>, RepositoryError> {
    let parts: Vec<&[u8]> = raw.split(|byte| *byte == 0).collect();
    let mut cursor = 0;
    let mut changes = Vec::new();
    while cursor < parts.len() {
        if parts[cursor].is_empty() {
            cursor += 1;
            continue;
        }
        let status = std::str::from_utf8(parts[cursor]).map_err(|_| git::malformed())?;
        let code = status
            .as_bytes()
            .first()
            .copied()
            .ok_or_else(git::malformed)?;
        cursor += 1;
        if code == b'R' || code == b'C' {
            if cursor + 1 >= parts.len() {
                return Err(git::malformed());
            }
            let old = git::text(parts[cursor]);
            let new = git::text(parts[cursor + 1]);
            cursor += 2;
            changes.push((code, vec![old, new]));
        } else {
            if cursor >= parts.len() {
                return Err(git::malformed());
            }
            let path = git::text(parts[cursor]);
            cursor += 1;
            changes.push((code, vec![path]));
        }
    }
    Ok(changes)
}

pub(super) fn ls_tree(
    root: &Path,
    oid: &Oid,
    reads: Deadline,
) -> Result<BTreeMap<String, Blob>, RepositoryError> {
    let raw = git::read(root, &["ls-tree", "-r", "-z", oid.as_str()], reads)?;
    let mut tree = BTreeMap::new();
    for record in raw.split(|byte| *byte == 0) {
        if record.is_empty() {
            continue;
        }
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(git::malformed)?;
        let mut fields = record[..tab].split(|byte| *byte == b' ');
        let mode = fields.next().ok_or_else(git::malformed)?;
        let _kind = fields.next();
        let oid = fields.next().ok_or_else(git::malformed)?;
        tree.insert(
            git::text(&record[tab + 1..]),
            Blob {
                mode: Mode::parse(mode).ok_or_else(git::malformed)?,
                oid: parse_oid(&git::text(oid))?,
            },
        );
    }
    Ok(tree)
}

pub(super) fn file_hashes_to(root: &Path, path: &str, oid: &Oid, reads: Deadline) -> bool {
    if path.contains('\n') || fs::symlink_metadata(root.join(path)).is_err() {
        return false;
    }
    git::read_with_input(
        root,
        &["hash-object", "--stdin-paths"],
        format!("{path}\n").into_bytes(),
        reads,
    )
    .ok()
    .is_some_and(|output| git::line(&output) == oid.as_str())
}

pub(super) fn parse_oid(text: &str) -> Result<Oid, RepositoryError> {
    Oid::try_from(text.trim().to_owned()).map_err(|_| git::malformed())
}

pub(super) fn parse_dropped(output: &str) -> Option<Oid> {
    let start = output.find("Dropped stash@{")?;
    let rest = &output[start..];
    let open = rest.find('(')?;
    let close = rest[open + 1..].find(')')?;
    Oid::try_from(rest[open + 1..open + 1 + close].to_owned()).ok()
}
