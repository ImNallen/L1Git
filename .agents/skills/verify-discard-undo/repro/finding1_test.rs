// Reproduces finding 1 on the real code. Paste this test, temporarily, into
// `mod tests` in crates/git-core/src/write/discard.rs (it uses that module's
// Repo fixture and `editing` hook), run
//   cargo test -p l1-git-core --lib finding1_stopped_redo -- --nocapture
// and remove it again. It fails ("the discarded edit to a is gone") while
// finding 1 is open and passes once a stopped Redo keeps the edit recoverable.
#[test]
#[cfg(unix)]
fn finding1_stopped_redo_then_another_write_keeps_the_edit() {
    let repo = Repo::new(&[("a", "one\n"), ("b", "one\n")]);
    repo.put("a", "work a\n");
    repo.put("b", "work b\n");
    let (operation, expect) = repo.request(&["a", "b"]);
    let applied = repo.coordinator.write(repo.path(), &operation, &expect).unwrap();
    repo.coordinator.undo(repo.path(), applied.id).unwrap();
    // Your editor saves b while Redo is placing files: Redo stops after a.
    let error = editing(repo.root.join("b"), Editor::InPlace, || {
        repo.coordinator.redo(repo.path(), applied.id)
    })
    .expect_err("b changed before its turn");
    eprintln!("redo: {}", error.message);
    // Any next write. Here: stage a new file c.
    repo.put("c", "c\n");
    let status = worktree_status(repo.path()).unwrap();
    let entries: Vec<StatusEntry> = status
        .entries
        .into_iter()
        .filter(|entry| serde_json::to_value(entry).unwrap()["path"] == "c")
        .collect();
    repo.coordinator
        .write(repo.path(), &Operation::StageFiles { entries }, &Expect { head: status.head })
        .unwrap();
    fn walk(dir: &Path) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .flat_map(|entry| {
                let path = entry.path();
                if path.is_dir() { walk(&path) } else { vec![path] }
            })
            .collect()
    }
    let copy_left = walk(&repo.undo())
        .iter()
        .any(|file| fs::read(file).is_ok_and(|bytes| bytes == b"work a\n"));
    assert!(
        copy_left || repo.read("a") == "work a\n",
        "the discarded edit to a is gone"
    );
}
