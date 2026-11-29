use super::patch::tests::{APPENDED, BLOCK, d};
use super::*;
use crate::{ChangeStatus, IndexObject, Moved, Oid, Sides};

const OID: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

fn modified(path: &str) -> StatusEntry {
    StatusEntry::Ordinary {
        path: path.to_owned(),
        submodule: None,
        sides: Sides::Unstaged {
            unstaged: ChangeStatus::Modified,
        },
        index: Some(IndexObject {
            mode: Mode::File,
            oid: Oid::try_from(OID.to_owned()).unwrap(),
        }),
    }
}

fn read(entry: StatusEntry, patch: SidePatch) -> Option<SideRead> {
    Some(SideRead { entry, patch })
}

fn text(patch: &str) -> SidePatch {
    SidePatch::Diff(PatchBytes::Text(patch.as_bytes().to_vec()))
}

fn kind(result: Result<Prepared, RepositoryError>) -> ErrorKind {
    result.map(|prepared| prepared.picked).unwrap_err().kind
}

const STALE: ErrorKind = ErrorKind::StaleView {
    reason: StaleReason::PathChanged,
};

#[test]
fn refuses_a_name_git_would_read_as_another_file_and_an_empty_choice_before_any_read() {
    let lines = |path| Part::new(Action::Stage, path, Picks::Lines(&[]), BLOCK);
    assert_eq!(lines("f").err().unwrap().kind, ErrorKind::UnchangedPath);
    for path in ["../f", ".git/config", "a\0b", "caf\u{FFFD}"] {
        let error = Part::new(Action::Stage, path, Picks::Hunk(0), BLOCK).err();
        assert_eq!(error.unwrap().kind, ErrorKind::UnsupportedPath, "{path:?}");
    }
}

#[test]
fn a_path_that_lists_no_change_or_whose_patch_differs_from_the_shown_one_is_stale() {
    let part = Part::new(Action::Stage, "f", Picks::Hunk(0), BLOCK).unwrap();
    assert_eq!(kind(part.prepare(None)), STALE);
    assert_eq!(
        kind(part.prepare(read(modified("f"), text(APPENDED)))),
        STALE
    );
    let prepared = part.prepare(read(modified("f"), text(BLOCK))).unwrap();
    assert_eq!(
        prepared.picked,
        partial_patch(BLOCK.as_bytes(), Picks::Hunk(0), Apply::Forward)
            .unwrap()
            .unwrap()
    );
}

#[test]
fn refuses_a_patch_with_no_text_and_a_move_git_add_n_started_whatever_was_shown() {
    let part = Part::new(Action::Stage, "f", Picks::Hunk(0), BLOCK).unwrap();
    let moved = StatusEntry::Renamed {
        path: "f".to_owned(),
        original: "e".to_owned(),
        how: Moved::Renamed,
        submodule: None,
        side: MoveSide::Unstaged {
            original: IndexObject {
                mode: Mode::File,
                oid: Oid::try_from(OID.to_owned()).unwrap(),
            },
        },
    };
    for fresh in [
        read(modified("f"), SidePatch::Diff(PatchBytes::Binary)),
        read(
            modified("f"),
            SidePatch::Diff(PatchBytes::TooLarge { bytes: 2 << 20 }),
        ),
        read(moved, text(APPENDED)),
    ] {
        assert_eq!(kind(part.prepare(fresh)), ErrorKind::UnsupportedPath);
    }
}

#[test]
fn judges_the_bytes_only_once_they_are_the_shown_ones() {
    let link = concat!(
        "diff --git a/f b/f\n",
        "index 1de565933b05f74c75ff9a6520af5f9f8a5a2f1d..27fa34919ae70aa0d7eaccdfbf393cfc440e7d25 120000\n",
        "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-target\n+other\n",
    );
    let shown_link = Part::new(Action::Unstage, "f", Picks::Hunk(0), link).unwrap();
    assert_eq!(
        kind(shown_link.prepare(read(modified("f"), text(link)))),
        ErrorKind::UnsupportedPath
    );
    let shown_text = Part::new(Action::Unstage, "f", Picks::Hunk(0), BLOCK).unwrap();
    assert_eq!(
        kind(shown_text.prepare(read(modified("f"), text(link)))),
        STALE
    );
    for picks in [Picks::Hunk(1), Picks::Lines(&[d(4)]), Picks::Lines(&[d(9)])] {
        let part = Part::new(Action::Stage, "f", picks, BLOCK).unwrap();
        assert_eq!(
            kind(part.prepare(read(modified("f"), text(BLOCK)))),
            ErrorKind::UnchangedPath
        );
    }
}

#[test]
fn compares_bytes_that_are_not_utf8_by_the_text_shown_for_them() {
    let latin = b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-caf\xe9\n+CAF\xe9\n";
    let shown = String::from_utf8_lossy(latin).into_owned();
    let part = Part::new(Action::Stage, "f", Picks::Hunk(0), &shown).unwrap();
    let fresh = SidePatch::Diff(PatchBytes::Text(latin.to_vec()));
    let prepared = part.prepare(read(modified("f"), fresh)).unwrap();
    assert!(prepared.picked.ends_with(b"-caf\xe9\n+CAF\xe9\n"));
}
