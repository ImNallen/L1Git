use super::*;

pub(in crate::write::partial) fn d(line: u32) -> LinePick {
    LinePick {
        side: LineSide::Deletions,
        line: NonZeroU32::new(line).unwrap(),
    }
}

fn a(line: u32) -> LinePick {
    LinePick {
        side: LineSide::Additions,
        line: NonZeroU32::new(line).unwrap(),
    }
}

fn built(patch: &str, picks: Picks<'_>, apply: Apply) -> String {
    let built = partial_patch(patch.as_bytes(), picks, apply)
        .unwrap()
        .expect("a change is left");
    String::from_utf8(built).unwrap()
}

fn refused(patch: &str, picks: Picks<'_>, apply: Apply) -> Refusal {
    partial_patch(patch.as_bytes(), picks, apply).unwrap_err()
}

const TWO_HUNKS: &str = concat!(
    "diff --git a/f b/f\n",
    "index 1111111111111111111111111111111111111111..2222222222222222222222222222222222222222 100644\n",
    "--- a/f\n",
    "+++ b/f\n",
    "@@ -1,6 +1,8 @@\n",
    " l1\n l2\n l3\n+A\n+B\n l4\n l5\n l6\n",
    "@@ -12,7 +14,7 @@ tail\n",
    " l12\n l13\n l14\n-l15\n+L15\n l16\n l17\n l18\n",
);

#[test]
fn reads_an_empty_line_as_blank_context_and_writes_it_with_its_space() {
    let suppressed = concat!(
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
        "@@ -1,4 +1,4 @@\n",
        "-a\n+A\n\n-b\n+B\n c\n",
    );
    assert_eq!(
        built(suppressed, Picks::Lines(&[d(1), a(1)]), Apply::Forward),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -1,4 +1,4 @@\n",
            "-a\n+A\n \n b\n c\n",
        )
    );
}

#[test]
fn a_forward_hunk_keeps_its_old_start_and_shifts_its_new_start_by_the_hunks_kept_before_it() {
    assert_eq!(
        built(TWO_HUNKS, Picks::Hunk(1), Apply::Forward),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -12,7 +12,7 @@ tail\n",
            " l12\n l13\n l14\n-l15\n+L15\n l16\n l17\n l18\n",
        )
    );
    assert_eq!(
        built(
            TWO_HUNKS,
            Picks::Lines(&[a(4), d(15), a(17)]),
            Apply::Forward
        ),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -1,6 +1,7 @@\n",
            " l1\n l2\n l3\n+A\n l4\n l5\n l6\n",
            "@@ -12,7 +13,7 @@ tail\n",
            " l12\n l13\n l14\n-l15\n+L15\n l16\n l17\n l18\n",
        )
    );
}

#[test]
fn a_reverse_hunk_keeps_its_new_start_and_shifts_its_old_start_by_the_hunks_kept_before_it() {
    assert_eq!(
        built(TWO_HUNKS, Picks::Hunk(1), Apply::Reverse),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -14,7 +14,7 @@ tail\n",
            " l12\n l13\n l14\n-l15\n+L15\n l16\n l17\n l18\n",
        )
    );
    assert_eq!(
        built(
            TWO_HUNKS,
            Picks::Lines(&[a(4), d(15), a(17)]),
            Apply::Reverse
        ),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -1,7 +1,8 @@\n",
            " l1\n l2\n l3\n+A\n B\n l4\n l5\n l6\n",
            "@@ -13,7 +14,7 @@ tail\n",
            " l12\n l13\n l14\n-l15\n+L15\n l16\n l17\n l18\n",
        )
    );
}

pub(in crate::write::partial) const BLOCK: &str = concat!(
    "diff --git a/f b/f\n",
    "--- a/f\n",
    "+++ b/f\n",
    "@@ -4,5 +4,5 @@\n",
    " line 4\n-line 5\n-line 6\n-line 7\n+five\n+six\n+seven\n line 8\n",
);

#[test]
fn emits_each_deletion_beside_the_addition_of_its_row() {
    assert_eq!(
        built(BLOCK, Picks::Lines(&[d(5), a(5)]), Apply::Forward),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -4,5 +4,5 @@\n",
            " line 4\n-line 5\n+five\n line 6\n line 7\n line 8\n",
        )
    );
    assert_eq!(
        built(BLOCK, Picks::Lines(&[d(6), a(6), a(7)]), Apply::Reverse),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -4,4 +4,5 @@\n",
            " line 4\n five\n-line 6\n+six\n+seven\n line 8\n",
        )
    );
}

#[test]
fn ignores_a_pick_on_a_context_line_and_refuses_one_on_no_line() {
    assert_eq!(
        built(
            BLOCK,
            Picks::Lines(&[d(4), a(4), d(5), a(5), a(8)]),
            Apply::Forward
        ),
        built(BLOCK, Picks::Lines(&[d(5), a(5)]), Apply::Forward),
    );
    assert_eq!(
        partial_patch(
            BLOCK.as_bytes(),
            Picks::Lines(&[d(4), a(8)]),
            Apply::Forward
        ),
        Ok(None)
    );
    assert_eq!(
        refused(BLOCK, Picks::Lines(&[d(5), d(9)]), Apply::Forward),
        Refusal::NotInDiff(d(9))
    );
    assert_eq!(
        refused(BLOCK, Picks::Lines(&[a(3)]), Apply::Forward),
        Refusal::NotInDiff(a(3))
    );
}

#[test]
fn refuses_a_hunk_index_past_the_last_hunk() {
    assert_eq!(
        refused(TWO_HUNKS, Picks::Hunk(2), Apply::Forward),
        Refusal::NoHunk { index: 2, hunks: 2 }
    );
    let no_hunks = "diff --git a/f b/f\nold mode 100644\nnew mode 100755\n";
    assert_eq!(
        refused(no_hunks, Picks::Hunk(0), Apply::Forward),
        Refusal::NoHunk { index: 0, hunks: 0 }
    );
}

pub(in crate::write::partial) const APPENDED: &str = concat!(
    "diff --git a/f b/f\n",
    "--- a/f\n",
    "+++ b/f\n",
    "@@ -1,3 +1,4 @@\n",
    " a\n b\n-c\n\\ No newline at end of file\n+c\n+d\n",
);

#[test]
fn refuses_a_line_after_one_without_a_newline_and_takes_the_newline_fix_with_it() {
    assert_eq!(
        refused(APPENDED, Picks::Lines(&[a(4)]), Apply::Forward),
        Refusal::NoNewlineSuccessor { unended: d(3) }
    );
    assert_eq!(
        built(APPENDED, Picks::Lines(&[d(3), a(3), a(4)]), Apply::Forward),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -1,3 +1,4 @@\n",
            " a\n b\n-c\n\\ No newline at end of file\n+c\n+d\n",
        )
    );
    assert_eq!(
        refused(APPENDED, Picks::Lines(&[d(3)]), Apply::Reverse),
        Refusal::NoNewlineSuccessor { unended: d(3) }
    );
    let shortened = concat!(
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
        "@@ -1,2 +1 @@\n",
        "-x\n-y\n+X\n\\ No newline at end of file\n",
    );
    assert_eq!(
        refused(shortened, Picks::Lines(&[a(1)]), Apply::Forward),
        Refusal::NoNewlineSuccessor { unended: a(1) }
    );
}

#[test]
fn keeps_a_no_newline_line_that_stays_last() {
    let last = concat!(
        "diff --git a/f b/f\n",
        "--- a/f\n",
        "+++ b/f\n",
        "@@ -1,3 +1,3 @@\n",
        "-a\n+A\n b\n-c\n\\ No newline at end of file\n+C\n\\ No newline at end of file\n",
    );
    assert_eq!(
        built(last, Picks::Lines(&[d(3), a(3)]), Apply::Forward),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -1,3 +1,3 @@\n",
            " a\n b\n-c\n\\ No newline at end of file\n+C\n\\ No newline at end of file\n",
        )
    );
    assert_eq!(
        built(last, Picks::Lines(&[d(1), a(1)]), Apply::Reverse),
        concat!(
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n",
            "@@ -1,3 +1,3 @@\n",
            "-a\n+A\n b\n C\n\\ No newline at end of file\n",
        )
    );
}

#[test]
fn refuses_a_second_section_a_link_a_submodule_and_a_copy() {
    let type_change = concat!(
        "diff --git a/link b/link\n",
        "deleted file mode 120000\n",
        "index 1de565933b05f74c75ff9a6520af5f9f8a5a2f1d..0000000000000000000000000000000000000000\n",
        "--- a/link\n+++ /dev/null\n@@ -1 +0,0 @@\n-target\n\\ No newline at end of file\n",
        "diff --git a/link b/link\n",
        "new file mode 100644\n",
        "index 0000000000000000000000000000000000000000..3f899ea7ab51da801dbacbf633c168b0591d7765\n",
        "--- /dev/null\n+++ b/link\n@@ -0,0 +1 @@\n+now a file\n",
    );
    assert_eq!(
        refused(type_change, Picks::Hunk(0), Apply::Forward),
        Refusal::SecondSection
    );
    let link = concat!(
        "diff --git a/link b/link\n",
        "index 1de565933b05f74c75ff9a6520af5f9f8a5a2f1d..27fa34919ae70aa0d7eaccdfbf393cfc440e7d25 120000\n",
        "--- a/link\n+++ b/link\n@@ -1 +1 @@\n",
        "-target\n\\ No newline at end of file\n+other\n\\ No newline at end of file\n",
    );
    assert_eq!(
        refused(link, Picks::Hunk(0), Apply::Forward),
        Refusal::Mode(Mode::Symlink)
    );
    let new_link = link.replace(" 120000\n", "\n").replace(
        "diff --git a/link b/link\n",
        "diff --git a/link b/link\nnew mode 120000\n",
    );
    assert_eq!(
        refused(&new_link, Picks::Hunk(0), Apply::Forward),
        Refusal::Mode(Mode::Symlink)
    );
    let submodule = concat!(
        "diff --git a/sub b/sub\n",
        "index 1111111111111111111111111111111111111111..2222222222222222222222222222222222222222 160000\n",
        "--- a/sub\n+++ b/sub\n@@ -1 +1 @@\n",
        "-Subproject commit 1111111111111111111111111111111111111111\n",
        "+Subproject commit 2222222222222222222222222222222222222222\n",
    );
    assert_eq!(
        refused(submodule, Picks::Hunk(0), Apply::Reverse),
        Refusal::Mode(Mode::Submodule)
    );
    let copy = concat!(
        "diff --git a/old.txt b/copy.txt\n",
        "similarity index 90%\n",
        "copy from old.txt\n",
        "copy to copy.txt\n",
        "index c9e9e05f445e6b772f19fea1449759b7458a446e..ba8f42d96d5feb97993a58063308b7e7b176d2f5 100644\n",
        "--- a/old.txt\n+++ b/copy.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n",
    );
    assert_eq!(refused(copy, Picks::Hunk(0), Apply::Reverse), Refusal::Copy);
}

#[test]
fn refuses_bytes_that_are_not_one_git_file_patch() {
    for patch in [
        "",
        "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b",
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,2 +1 @@\n-a\n+b\n",
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n+c\n",
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\nnot a hunk\n",
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n\\ No newline at end of file\n-a\n+b\n",
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -0 +1 @@\n a\n",
        "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -+1 +1 @@\n-a\n+b\n",
        "diff --git a/f b/f\nold mode 100664\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a/f b/f\n--- f\n+++ f\n@@ -1 +1 @@\n-a\n+b\n",
        "diff --git a/f b/f\n@@ -1 +1 @@\n-a\n+b\n",
    ] {
        assert_eq!(
            partial_patch(patch.as_bytes(), Picks::Hunk(0), Apply::Forward),
            Err(Refusal::Malformed),
            "{patch:?}"
        );
    }
}

#[test]
fn drops_mode_lines_and_the_index_line_of_a_modification() {
    let mode = concat!(
        "diff --git a/mode.sh b/mode.sh\n",
        "old mode 100644\n",
        "new mode 100755\n",
        "index 28ce6a8b26aa170e1de65536fe8abe1832bd3242..3d3fffbbfd74e37fb6e9ce38b0ef7e97da0f2d3d\n",
        "--- a/mode.sh\n+++ b/mode.sh\n@@ -1 +1,2 @@\n m\n+n\n",
    );
    assert_eq!(
        built(mode, Picks::Hunk(0), Apply::Forward),
        "diff --git a/mode.sh b/mode.sh\n--- a/mode.sh\n+++ b/mode.sh\n@@ -1,1 +1,2 @@\n m\n+n\n"
    );
}

#[test]
fn edits_a_rename_destination_in_place() {
    let rename = concat!(
        "diff --git a/old.txt b/new.txt\n",
        "similarity index 91%\n",
        "rename from old.txt\n",
        "rename to new.txt\n",
        "index c9e9e05f445e6b772f19fea1449759b7458a446e..ba8f42d96d5feb97993a58063308b7e7b176d2f5 100644\n",
        "--- a/old.txt\n+++ b/new.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n",
    );
    assert_eq!(
        built(rename, Picks::Hunk(0), Apply::Reverse),
        "diff --git a/new.txt b/new.txt\n--- a/new.txt\n+++ b/new.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n"
    );
}

const CREATION: &str = concat!(
    "diff --git a/n.txt b/n.txt\n",
    "new file mode 100644\n",
    "index 0000000000000000000000000000000000000000..f384549cbeb481e437091320de6d1f2e15e11b4a\n",
    "--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,4 @@\n+one\n+two\n+three\n+four\n",
);

#[test]
fn keeps_a_creation_that_keeps_no_old_lines_and_otherwise_makes_it_a_modification() {
    assert_eq!(
        built(CREATION, Picks::Lines(&[a(1), a(3)]), Apply::Forward),
        concat!(
            "diff --git a/n.txt b/n.txt\n",
            "new file mode 100644\n",
            "index 0000000000000000000000000000000000000000..f384549cbeb481e437091320de6d1f2e15e11b4a\n",
            "--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+one\n+three\n",
        )
    );
    assert_eq!(built(CREATION, Picks::Hunk(0), Apply::Reverse), CREATION);
    assert_eq!(
        built(CREATION, Picks::Lines(&[a(2)]), Apply::Reverse),
        "diff --git a/n.txt b/n.txt\n--- a/n.txt\n+++ b/n.txt\n@@ -1,3 +1,4 @@\n one\n+two\n three\n four\n"
    );
}

const DELETION: &str = concat!(
    "diff --git a/g.txt b/g.txt\n",
    "deleted file mode 100644\n",
    "index 9a2bb5cbe9a0a3da5ac3ca1c96b6bbd3bc8e94de..0000000000000000000000000000000000000000\n",
    "--- a/g.txt\n+++ /dev/null\n@@ -1,4 +0,0 @@\n-d1\n-d2\n-d3\n-d4\n",
);

#[test]
fn keeps_a_deletion_that_keeps_no_new_lines_and_otherwise_makes_it_a_modification() {
    assert_eq!(
        built(DELETION, Picks::Lines(&[d(1), d(4)]), Apply::Reverse),
        concat!(
            "diff --git a/g.txt b/g.txt\n",
            "deleted file mode 100644\n",
            "index 9a2bb5cbe9a0a3da5ac3ca1c96b6bbd3bc8e94de..0000000000000000000000000000000000000000\n",
            "--- a/g.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-d1\n-d4\n",
        )
    );
    assert_eq!(
        built(DELETION, Picks::Lines(&[d(2), d(3)]), Apply::Forward),
        "diff --git a/g.txt b/g.txt\n--- a/g.txt\n+++ b/g.txt\n@@ -1,4 +1,2 @@\n d1\n-d2\n-d3\n d4\n"
    );
}

#[test]
fn keeps_a_quoted_name_quoted_and_the_tab_after_a_name_with_a_space() {
    let quoted = concat!(
        "diff --git \"a/tab\\there.txt\" \"b/tab\\there.txt\"\n",
        "index bca70f35318f31dd1d1d1d2d2e64c19b880899ff..8a08eba85c872cd83776ed37dd9c6de453c789c2 100644\n",
        "--- \"a/tab\\there.txt\"\n+++ \"b/tab\\there.txt\"\n@@ -1 +1,2 @@\n q\n+r\n",
    );
    assert_eq!(
        built(quoted, Picks::Hunk(0), Apply::Forward),
        concat!(
            "diff --git \"a/tab\\there.txt\" \"b/tab\\there.txt\"\n",
            "--- \"a/tab\\there.txt\"\n+++ \"b/tab\\there.txt\"\n@@ -1,1 +1,2 @@\n q\n+r\n",
        )
    );
    let spaced = concat!(
        "diff --git a/a b.txt b/a b.txt\n",
        "deleted file mode 100644\n",
        "index 587be6b4c3f93f93c489c0111bba5596147a26cb..0000000000000000000000000000000000000000\n",
        "--- a/a b.txt\t\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-x\n-y\n",
    );
    assert_eq!(
        built(spaced, Picks::Lines(&[d(2)]), Apply::Forward),
        "diff --git a/a b.txt b/a b.txt\n--- a/a b.txt\t\n+++ b/a b.txt\t\n@@ -1,2 +1,1 @@\n x\n-y\n"
    );
    let renamed_quoted = concat!(
        "diff --git a/old \"b/new \\\"one\\\".txt\"\n",
        "similarity index 80%\n",
        "rename from old\n",
        "rename to \"new \\\"one\\\".txt\"\n",
        "--- a/old\n+++ \"b/new \\\"one\\\".txt\"\t\n@@ -1 +1 @@\n-x\n+y\n",
    );
    assert_eq!(
        built(renamed_quoted, Picks::Hunk(0), Apply::Forward),
        concat!(
            "diff --git \"a/new \\\"one\\\".txt\" \"b/new \\\"one\\\".txt\"\n",
            "--- \"a/new \\\"one\\\".txt\"\t\n+++ \"b/new \\\"one\\\".txt\"\t\n@@ -1,1 +1,1 @@\n-x\n+y\n",
        )
    );
}
