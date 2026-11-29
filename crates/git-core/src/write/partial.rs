use super::{
    discard::{self, After},
    files::unsupported,
    index::{self, Rows},
    txn::Txn,
};
use crate::{
    ErrorKind, Mode, MoveSide, PatchContext, RepositoryError, Side, StaleReason, StatusEntry, git,
    status::{self, PatchBytes, SidePatch, SideRead},
};
use patch::{Refusal, partial_patch};
use serde::{Deserialize, Serialize};
use std::{num::NonZeroU32, path::Path};

mod patch;

/// One line of the patch the user saw, as `@pierre/diffs` names a selected
/// line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinePick {
    pub side: LineSide,
    /// Counted from 1: the old file's line for a deletion, the new file's for
    /// an addition.
    pub line: NonZeroU32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineSide {
    Deletions,
    Additions,
}

impl LineSide {
    const fn file(self) -> &'static str {
        match self {
            Self::Deletions => "old",
            Self::Additions => "new",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Picks<'p> {
    Hunk(u32),
    Lines(&'p [LinePick]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Apply {
    Forward,
    Reverse,
}

impl Apply {
    /// `--whitespace=nowarn` beats `apply.whitespace`, which would refuse a
    /// shown line or strip its spaces.
    pub(super) const fn args(self) -> &'static [&'static str] {
        match self {
            Self::Forward => &["apply", "--cached", "--whitespace=nowarn", "-"],
            Self::Reverse => &["apply", "--cached", "--reverse", "--whitespace=nowarn", "-"],
        }
    }

    const fn applies_to(self) -> LineSide {
        match self {
            Self::Forward => LineSide::Deletions,
            Self::Reverse => LineSide::Additions,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Stage,
    Unstage,
    Discard,
}

impl Action {
    const fn side(self) -> Side {
        match self {
            Self::Stage | Self::Discard => Side::Unstaged,
            Self::Unstage => Side::Staged,
        }
    }

    pub(super) const fn apply(self) -> Apply {
        match self {
            Self::Stage => Apply::Forward,
            Self::Unstage | Self::Discard => Apply::Reverse,
        }
    }

    pub(super) const fn verb(self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::Unstage => "unstage",
            Self::Discard => "discard",
        }
    }
}

pub(super) struct Part<'o> {
    action: Action,
    path: &'o str,
    picks: Picks<'o>,
    shown: &'o str,
}

pub(super) struct Prepared {
    pub(super) fresh: Vec<u8>,
    pub(super) picked: Vec<u8>,
}

impl<'o> Part<'o> {
    pub(super) fn new(
        action: Action,
        path: &'o str,
        picks: Picks<'o>,
        shown: &'o str,
    ) -> Result<Self, RepositoryError> {
        status::check(path)?;
        if !names_one_file(path) {
            return Err(unsupported(format!(
                "L1 Git cannot {} part of a file whose name holds a NUL byte or is not valid UTF-8.",
                action.verb()
            )));
        }
        if let Picks::Lines([]) = picks {
            return Err(RepositoryError::new(
                ErrorKind::UnchangedPath,
                "Choose at least one line.",
            ));
        }
        Ok(Self {
            action,
            path,
            picks,
            shown,
        })
    }

    pub(super) const fn action(&self) -> Action {
        self.action
    }

    pub(super) const fn path(&self) -> &'o str {
        self.path
    }

    pub(super) fn read(&self, txn: &Txn<'_>) -> Result<Prepared, RepositoryError> {
        let fresh = status::read_side(
            &txn.repo().root,
            self.path,
            self.action.side(),
            PatchContext::Hunks,
            txn.deadline().reads(),
        )?;
        self.prepare(fresh)
    }

    fn prepare(&self, fresh: Option<SideRead>) -> Result<Prepared, RepositoryError> {
        let Some(SideRead { entry, patch }) = fresh else {
            return Err(changed());
        };
        let fresh = self.splittable_text(patch)?;
        self.refuse_entry(&entry)?;
        if !self.is_shown(&fresh) {
            return Err(changed());
        }
        let picked = self.picked_from_shown(&fresh)?;
        Ok(Prepared { fresh, picked })
    }

    fn splittable_text(&self, patch: SidePatch) -> Result<Vec<u8>, RepositoryError> {
        match patch {
            SidePatch::Diff(PatchBytes::Text(bytes)) => Ok(bytes),
            SidePatch::Diff(PatchBytes::Binary) => {
                Err(self.cannot("Git shows it as a binary file"))
            }
            SidePatch::Diff(PatchBytes::TooLarge { .. }) => {
                Err(self.cannot("its diff is too large to show"))
            }
            SidePatch::Submodule(_) => Err(self.cannot("it is a submodule")),
            SidePatch::Conflicted { .. } => Err(self.cannot("it has a conflict")),
        }
    }

    fn is_shown(&self, fresh: &[u8]) -> bool {
        String::from_utf8_lossy(fresh) == self.shown
    }

    fn picked_from_shown(&self, fresh: &[u8]) -> Result<Vec<u8>, RepositoryError> {
        partial_patch(fresh, self.picks, self.action.apply())
            .map_err(|refusal| self.refused(refusal))?
            .ok_or_else(|| {
                RepositoryError::new(
                    ErrorKind::UnchangedPath,
                    format!(
                        "The chosen lines of {} hold no change to {}.",
                        self.path,
                        self.action.verb()
                    ),
                )
            })
    }

    fn refuse_entry(&self, entry: &StatusEntry) -> Result<(), RepositoryError> {
        match entry {
            StatusEntry::Ordinary {
                submodule: Some(_), ..
            }
            | StatusEntry::Renamed {
                submodule: Some(_), ..
            } => Err(self.cannot("it is a submodule")),
            StatusEntry::Renamed {
                original,
                side: MoveSide::Unstaged { .. },
                ..
            } => Err(self.cannot(&format!(
                "Git shows it as a move from {original}, which git add -N started"
            ))),
            StatusEntry::Ordinary { .. }
            | StatusEntry::Renamed { .. }
            | StatusEntry::Unmerged { .. }
            | StatusEntry::Untracked { .. } => Ok(()),
        }
    }

    fn cannot(&self, because: &str) -> RepositoryError {
        unsupported(format!(
            "L1 Git can only {} all of {}, because {because}.",
            self.action.verb(),
            self.path
        ))
    }

    fn refused(&self, refusal: Refusal) -> RepositoryError {
        let (path, verb) = (self.path, self.action.verb());
        match refusal {
            Refusal::SecondSection => self.cannot("Git shows its type change as two changes"),
            Refusal::Mode(Mode::Symlink) => self.cannot("it is a symbolic link"),
            Refusal::Mode(Mode::Submodule) => self.cannot("it is a submodule"),
            Refusal::Mode(mode @ (Mode::File | Mode::Executable)) => {
                self.cannot(&format!("Git shows it with mode {}", mode.octal()))
            }
            Refusal::Copy => self.cannot("Git shows it as a copy of another file"),
            Refusal::NoNewlineSuccessor {
                unended: LinePick { side, line },
            } => unsupported(format!(
                "L1 Git cannot {verb} only these lines of {path}, because line {line} of the {} file has no newline at its end and a chosen line would follow it. Include the change to that line, or {verb} the whole file.",
                side.file()
            )),
            Refusal::NoHunk { index, hunks } => RepositoryError::new(
                ErrorKind::UnchangedPath,
                format!(
                    "The diff of {path} has {hunks} {}, so it has no hunk {index}, counting from 0.",
                    if hunks == 1 { "hunk" } else { "hunks" }
                ),
            ),
            Refusal::NotInDiff(LinePick { side, line }) => RepositoryError::new(
                ErrorKind::UnchangedPath,
                format!(
                    "Line {line} of the {} file is not in the diff of {path}.",
                    side.file()
                ),
            ),
            Refusal::Malformed => git::malformed(),
        }
    }
}

pub(super) fn check_out_without_picks(
    txn: &Txn<'_>,
    rows: &Rows,
    part: &Part<'_>,
    prepared: Prepared,
    checkout: &Path,
) -> Result<After, RepositoryError> {
    let scratch = txn.scratch_index("partial")?;
    let deadline = txn.deadline();
    let path = part.path;
    let seed: Vec<u8> = index::at(rows, path)
        .iter()
        .filter(|entry| entry.stage == 0)
        .flat_map(|entry| {
            format!("{} {} 0\t{path}\0", entry.mode.octal(), entry.oid.as_str()).into_bytes()
        })
        .collect();
    if !seed.is_empty() {
        txn.git_on(&scratch, &["update-index", "-z", "--index-info"])
            .input(seed)
            .run(deadline)?
            .succeeded()?;
    }
    for (apply, patch) in [
        (Apply::Forward, prepared.fresh),
        (Apply::Reverse, prepared.picked),
    ] {
        txn.git_on(&scratch, apply.args())
            .input(patch)
            .run(deadline)?
            .succeeded()?;
    }
    let listed = txn
        .git_on(
            &scratch,
            &["--literal-pathspecs", "ls-files", "-z", "--", path],
        )
        .run(deadline)?
        .succeeded()?;
    if listed.is_empty() {
        return Ok(After::Absent);
    }
    let prefix = discard::checkout_prefix(checkout);
    txn.git_on(
        &scratch,
        &["checkout-index", &prefix, "-f", "-z", "--stdin"],
    )
    .input(index::nul_separated([path]))
    .run(deadline)?
    .succeeded()?;
    Ok(After::Checkout)
}

fn names_one_file(path: &str) -> bool {
    !path.contains(['\0', char::REPLACEMENT_CHARACTER])
}

fn changed() -> RepositoryError {
    RepositoryError::stale(
        StaleReason::PathChanged,
        "This file changed. Refresh to see its current diff.",
    )
}

#[cfg(test)]
mod tests;
