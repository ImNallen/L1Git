use super::edit::Seen;
use super::*;

const OID: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

fn entry(stage: u8, intent_to_add: bool) -> IndexEntry {
    IndexEntry {
        mode: Mode::File,
        oid: Oid::try_from(OID.to_owned()).unwrap(),
        stage,
        intent_to_add,
        skip_worktree: false,
        assume_unchanged: false,
    }
}

#[test]
fn parses_debug_records_whose_paths_hold_newlines() {
    let debug = "  ctime: 0:0\n  mtime: 0:0\n  dev: 0\tino: 0\n  uid: 0\tgid: 0\n  size: 0\tflags: 20004000\n";
    let plain = debug.replace("20004000", "1000");
    let output = format!("100644 {OID} 0\tnew\nline\0{debug}100644 {OID} 1\tx\0{plain}");
    assert_eq!(
        parse_debug(output.as_bytes()).unwrap(),
        Rows::from([
            (b"new\nline".to_vec(), vec![entry(0, true)]),
            (b"x".to_vec(), vec![entry(1, false)]),
        ])
    );
    assert!(parse_debug(format!("100644 {OID} 0\tx\0").as_bytes()).is_err());
}

#[test]
fn a_part_write_that_would_change_another_path_does_not_ask_to_choose_it() {
    let claimed = BTreeSet::from(["f.txt"]);
    let unchosen = || vec!["g.txt".to_owned()];
    assert_eq!(
        not_chosen("stage", Scope::Paths, &claimed, unchosen()).message,
        "Git would also stage paths you did not choose: g.txt. Refresh, choose them too, and try again."
    );
    assert_eq!(
        not_chosen("stage", Scope::Part("f.txt"), &claimed, unchosen()).message,
        "Git would also stage g.txt along with part of f.txt, so L1 Git changed nothing. Refresh and try again, or stage f.txt with Git."
    );
}

#[test]
fn a_staged_blob_matches_an_intent_to_add_entry_deleted_from_disk() {
    let object = IndexObject {
        mode: Mode::File,
        oid: Oid::try_from(OID.to_owned()).unwrap(),
    };
    assert!(Seen::Staged(object.clone()).matches(&[entry(0, true)]));
    assert!(Seen::Staged(object).matches(&[entry(0, false)]));
    assert!(Seen::IntentToAdd.matches(&[entry(0, true)]));
    assert!(!Seen::IntentToAdd.matches(&[entry(0, false)]));
    assert!(!Seen::Absent.matches(&[entry(0, true)]));
}
