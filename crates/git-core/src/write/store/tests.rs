use super::*;

fn log(entries: u64, undone: usize) -> Log {
    Log {
        version: VERSION,
        common_dir: String::new(),
        repository: Identity {
            device: 0,
            inode: 0,
            created: None,
        },
        entries: (1..=entries).map(EntryId).collect(),
        undone,
        pending: None,
    }
}

#[test]
fn a_new_entry_drops_the_redo_entries_then_the_oldest_past_the_cap() {
    assert_eq!(
        log(5, 2).pushed(EntryId(9)).entries,
        [1, 2, 3, 9].map(EntryId)
    );
    let full = log(100, 0).pushed(EntryId(200)).entries;
    assert_eq!(full.len(), MAX_ENTRIES);
    assert_eq!(full.first(), Some(&EntryId(2)));
    assert_eq!(full.last(), Some(&EntryId(200)));
}

#[test]
fn dropping_entries_keeps_the_order_and_the_cursor_among_the_rest() {
    let gone = |ids: &[u64]| ids.iter().copied().map(EntryId).collect();
    let history = log(5, 2);
    let dropped = history.without(&gone(&[2, 4]));
    assert_eq!(dropped.entries, [1, 3, 5].map(EntryId));
    assert_eq!(dropped.next_undo(), Some(EntryId(3)));
    assert_eq!(dropped.next_redo(), Some(EntryId(5)));
    let undone = history.without(&gone(&[4, 5]));
    assert_eq!(undone.next_undo(), Some(EntryId(3)));
    assert_eq!(undone.next_redo(), None);
    assert_eq!(log(3, 0).without(&gone(&[3])).next_undo(), Some(EntryId(2)));
}

#[test]
fn undo_and_redo_walk_one_cursor() {
    let history = log(3, 1);
    assert_eq!(history.next_undo(), Some(EntryId(2)));
    assert_eq!(history.next_redo(), Some(EntryId(3)));
    assert!(matches!(
        history.position(EntryId(3), Direction::Undo),
        Position::AlreadyDone
    ));
    assert!(matches!(
        history.position(EntryId(2), Direction::Undo),
        Position::Next(_)
    ));
    assert!(matches!(
        history.position(EntryId(1), Direction::Redo),
        Position::Elsewhere
    ));
    let all = log(2, 2);
    assert_eq!(all.next_undo(), None);
    assert_eq!(all.stepped(Direction::Redo).next_undo(), Some(EntryId(1)));
}
