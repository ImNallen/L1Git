use super::Area;
use std::path::{Path, PathBuf};

/// Where one watched worktree keeps its files, as Git reports them,
/// canonicalized. A main worktree's git dir is its common dir. A linked
/// worktree's is `<common dir>/worktrees/<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Layout {
    pub(super) root: PathBuf,
    pub(super) git_dir: PathBuf,
    pub(super) common_dir: PathBuf,
}

impl Layout {
    pub(super) fn is_main(&self) -> bool {
        self.git_dir == self.common_dir
    }

    pub(super) fn covers(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
            || path.starts_with(&self.git_dir)
            || path.starts_with(&self.common_dir)
    }
}

/// What one changed path means for one watched worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Touched {
    Area(Area),
    /// A working tree path. It counts as `Area::Files` unless Git ignores it
    /// or it lies inside a nested repository, which only the disk can tell.
    File(PathBuf),
    /// A Git lock file. It changes nothing by itself, but a reread waits until
    /// it is gone.
    Lock(PathBuf),
    Ignored,
}

/// Classifies `path` against `layout` by its place alone. It reads no disk.
pub(super) fn classify(layout: &Layout, path: &Path) -> Touched {
    let main = layout.is_main();
    if let Ok(inside) = path.strip_prefix(&layout.git_dir) {
        if is_lock(path) {
            return Touched::Lock(path.to_owned());
        }
        if let Some(area) = worktree_state(&names(inside), main) {
            return Touched::Area(area);
        }
        if !main {
            return Touched::Ignored;
        }
    }
    if let Ok(inside) = path.strip_prefix(&layout.common_dir) {
        if is_lock(path) {
            return Touched::Lock(path.to_owned());
        }
        return shared_state(&names(inside)).map_or(Touched::Ignored, Touched::Area);
    }
    if let Ok(inside) = path.strip_prefix(&layout.root) {
        // Another repository's git dir, or a linked worktree's `.git` file.
        if inside.components().any(|part| part.as_os_str() == ".git") {
            return Touched::Ignored;
        }
        return Touched::File(path.to_owned());
    }
    Touched::Ignored
}

/// What lives in a worktree's own git dir.
fn worktree_state(names: &[&str], main: bool) -> Option<Area> {
    Some(match names {
        ["index"] => Area::Index,
        ["HEAD"] => Area::Refs,
        [
            "MERGE_HEAD" | "MERGE_MSG" | "MERGE_MODE" | "AUTO_MERGE" | "CHERRY_PICK_HEAD"
            | "REVERT_HEAD" | "REBASE_HEAD",
        ] => Area::Operation,
        [name] if name.starts_with("BISECT_") => Area::Operation,
        ["rebase-merge" | "rebase-apply" | "sequencer", ..] | ["refs", "bisect", ..] => {
            Area::Operation
        }
        // A linked worktree keeps its per-worktree refs here, and in a
        // reftable repository its HEAD too.
        ["refs" | "reftable", ..] if !main => Area::Refs,
        _ => return None,
    })
}

/// What every worktree of a repository shares in its common dir.
fn shared_state(names: &[&str]) -> Option<Area> {
    Some(match names {
        // The main worktree's bisect refs, which `worktree_state` took for it.
        ["refs", "bisect", ..] => return None,
        ["refs", ..]
        | ["packed-refs"]
        | ["reftable", ..]
        | ["logs", "refs", "stash"]
        | ["config"] => Area::Refs,
        // Every worktree of a repository sees the list change, so a bare
        // repository's linked worktrees see `git worktree add` and `remove`.
        ["worktrees"] | ["worktrees", _] | ["worktrees", _, "gitdir" | "locked"] => Area::Worktrees,
        _ => return None,
    })
}

/// Whether `path` is a remote-tracking ref or a tag, or its lock: what a
/// fetch or a push writes while it holds the gate alone.
pub(super) fn fetched(layout: &Layout, path: &Path) -> bool {
    path.strip_prefix(&layout.common_dir).is_ok_and(|inside| {
        matches!(
            names(inside).as_slice(),
            ["refs", "remotes" | "tags", _, ..]
        )
    })
}

/// A Git lock file: `index.lock`, `HEAD.lock`, a ref's lock, `packed-refs.lock`.
/// No ref name may end in `.lock`.
fn is_lock(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.len() > ".lock".len() && name.ends_with(".lock"))
}

/// A path's components, with a name that is not UTF-8 as one that matches
/// nothing.
fn names(path: &Path) -> Vec<&str> {
    path.components()
        .map(|part| part.as_os_str().to_str().unwrap_or("\u{fffd}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_layout() -> Layout {
        Layout {
            root: PathBuf::from("/r"),
            git_dir: PathBuf::from("/r/.git"),
            common_dir: PathBuf::from("/r/.git"),
        }
    }

    fn linked_layout() -> Layout {
        Layout {
            root: PathBuf::from("/w/feature"),
            git_dir: PathBuf::from("/r/.git/worktrees/feature"),
            common_dir: PathBuf::from("/r/.git"),
        }
    }

    fn of(layout: &Layout, path: &str) -> Touched {
        classify(layout, Path::new(path))
    }

    fn file(path: &str) -> Touched {
        Touched::File(PathBuf::from(path))
    }

    fn lock(path: &str) -> Touched {
        Touched::Lock(PathBuf::from(path))
    }

    const IGNORED: Touched = Touched::Ignored;

    #[test]
    fn the_main_worktree_sorts_each_path_into_its_area() {
        use Area::*;
        let layout = main_layout();
        let cases = [
            ("/r/src/main.rs", file("/r/src/main.rs")),
            ("/r/Cargo.lock", file("/r/Cargo.lock")),
            ("/r/.main.rs.swp", file("/r/.main.rs.swp")),
            ("/r", file("/r")),
            ("/r/.git/index", Touched::Area(Index)),
            ("/r/.git/HEAD", Touched::Area(Refs)),
            ("/r/.git/refs/heads/main", Touched::Area(Refs)),
            ("/r/.git/refs/heads/topic/a", Touched::Area(Refs)),
            ("/r/.git/refs/stash", Touched::Area(Refs)),
            ("/r/.git/refs/tags/v1", Touched::Area(Refs)),
            ("/r/.git/packed-refs", Touched::Area(Refs)),
            ("/r/.git/reftable/tables.list", Touched::Area(Refs)),
            ("/r/.git/logs/refs/stash", Touched::Area(Refs)),
            ("/r/.git/config", Touched::Area(Refs)),
            ("/r/.git/MERGE_HEAD", Touched::Area(Operation)),
            ("/r/.git/MERGE_MSG", Touched::Area(Operation)),
            ("/r/.git/AUTO_MERGE", Touched::Area(Operation)),
            ("/r/.git/CHERRY_PICK_HEAD", Touched::Area(Operation)),
            ("/r/.git/REVERT_HEAD", Touched::Area(Operation)),
            ("/r/.git/REBASE_HEAD", Touched::Area(Operation)),
            ("/r/.git/rebase-merge", Touched::Area(Operation)),
            ("/r/.git/rebase-merge/msgnum", Touched::Area(Operation)),
            ("/r/.git/rebase-apply/next", Touched::Area(Operation)),
            ("/r/.git/sequencer/todo", Touched::Area(Operation)),
            ("/r/.git/BISECT_LOG", Touched::Area(Operation)),
            ("/r/.git/refs/bisect/bad", Touched::Area(Operation)),
            ("/r/.git/worktrees", Touched::Area(Worktrees)),
            ("/r/.git/worktrees/feature", Touched::Area(Worktrees)),
            ("/r/.git/worktrees/feature/gitdir", Touched::Area(Worktrees)),
            ("/r/.git/worktrees/feature/locked", Touched::Area(Worktrees)),
            ("/r/.git/worktrees/feature/HEAD", IGNORED),
            ("/r/.git/worktrees/feature/index", IGNORED),
            ("/r/.git/worktrees/feature/rebase-merge/done", IGNORED),
        ];
        for (path, expected) in cases {
            assert_eq!(of(&layout, path), expected, "{path}");
        }
    }

    #[test]
    fn objects_logs_hooks_and_scratch_files_are_ignored() {
        let layout = main_layout();
        for path in [
            "/r/.git",
            "/r/.git/objects/ab/cdef",
            "/r/.git/objects/pack/pack-1.pack",
            "/r/.git/objects/pack/pack-1.idx",
            "/r/.git/logs/HEAD",
            "/r/.git/logs/refs/heads/main",
            "/r/.git/FETCH_HEAD",
            "/r/.git/ORIG_HEAD",
            "/r/.git/COMMIT_EDITMSG",
            "/r/.git/hooks/pre-commit",
            "/r/.git/info/exclude",
            "/r/.git/description",
            "/r/.git/modules/sub/index",
            "/elsewhere/file",
            "/rest/file",
        ] {
            assert_eq!(of(&layout, path), Touched::Ignored, "{path}");
        }
    }

    #[test]
    fn git_lock_files_wait_but_working_tree_locks_are_files() {
        let layout = main_layout();
        for path in [
            "/r/.git/index.lock",
            "/r/.git/HEAD.lock",
            "/r/.git/packed-refs.lock",
            "/r/.git/refs/heads/main.lock",
            "/r/.git/config.lock",
            "/r/.git/worktrees/feature/index.lock",
        ] {
            assert_eq!(of(&layout, path), lock(path), "{path}");
        }
        assert_eq!(of(&layout, "/r/yarn.lock"), file("/r/yarn.lock"));
        assert_eq!(of(&layout, "/r/.lock"), file("/r/.lock"));
        let linked = linked_layout();
        for path in [
            "/r/.git/worktrees/feature/index.lock",
            "/r/.git/refs/heads/topic.lock",
        ] {
            assert_eq!(of(&linked, path), lock(path), "{path}");
        }
    }

    #[test]
    fn a_linked_worktree_reads_its_own_git_dir_and_the_shared_refs() {
        use Area::*;
        let layout = linked_layout();
        let cases = [
            ("/w/feature/src/lib.rs", file("/w/feature/src/lib.rs")),
            ("/w/feature/.git", Touched::Ignored),
            ("/r/.git/worktrees/feature/index", Touched::Area(Index)),
            ("/r/.git/worktrees/feature/HEAD", Touched::Area(Refs)),
            (
                "/r/.git/worktrees/feature/rebase-merge/msgnum",
                Touched::Area(Operation),
            ),
            (
                "/r/.git/worktrees/feature/MERGE_HEAD",
                Touched::Area(Operation),
            ),
            (
                "/r/.git/worktrees/feature/BISECT_LOG",
                Touched::Area(Operation),
            ),
            (
                "/r/.git/worktrees/feature/refs/bisect/bad",
                Touched::Area(Operation),
            ),
            (
                "/r/.git/worktrees/feature/refs/worktree/x",
                Touched::Area(Refs),
            ),
            ("/r/.git/worktrees/feature/gitdir", Touched::Ignored),
            ("/r/.git/worktrees/feature/logs/HEAD", Touched::Ignored),
            ("/r/.git/refs/heads/main", Touched::Area(Refs)),
            ("/r/.git/packed-refs", Touched::Area(Refs)),
            ("/r/.git/logs/refs/stash", Touched::Area(Refs)),
            ("/r/.git/config", Touched::Area(Refs)),
            // The main worktree's own state, and other linked worktrees.
            ("/r/.git/HEAD", Touched::Ignored),
            ("/r/.git/index", Touched::Ignored),
            ("/r/.git/MERGE_HEAD", Touched::Ignored),
            ("/r/.git/rebase-merge/done", Touched::Ignored),
            ("/r/.git/refs/bisect/bad", Touched::Ignored),
            ("/r/.git/worktrees/other/HEAD", Touched::Ignored),
            ("/r/.git/worktrees/other/index", Touched::Ignored),
            // The list of worktrees changes for every worktree.
            ("/r/.git/worktrees", Touched::Area(Worktrees)),
            ("/r/.git/worktrees/other", Touched::Area(Worktrees)),
            ("/r/.git/worktrees/other/gitdir", Touched::Area(Worktrees)),
            ("/r/.git/worktrees/other/locked", Touched::Area(Worktrees)),
            ("/r/.git/objects/ab/cd", Touched::Ignored),
            ("/r/src/main.rs", Touched::Ignored),
        ];
        for (path, expected) in cases {
            assert_eq!(of(&layout, path), expected, "{path}");
        }
    }

    #[test]
    fn reftable_stacks_are_refs_and_their_locks_wait() {
        let main = main_layout();
        let linked = linked_layout();
        let common = [
            "/r/.git/reftable/tables.list",
            "/r/.git/reftable/0x000000000001-0x000000000002-5faa32ce.ref",
        ];
        // A linked worktree keeps its HEAD and its own refs in its own stack.
        let own = [
            "/r/.git/worktrees/feature/reftable/tables.list",
            "/r/.git/worktrees/feature/reftable/0x000000000001-0x000000000003-f4d20476.ref",
        ];
        for path in common {
            assert_eq!(of(&main, path), Touched::Area(Area::Refs), "{path}");
            assert_eq!(of(&linked, path), Touched::Area(Area::Refs), "{path}");
        }
        for path in own {
            assert_eq!(of(&linked, path), Touched::Area(Area::Refs), "{path}");
            assert_eq!(of(&main, path), IGNORED, "{path}");
        }
        for path in [
            "/r/.git/reftable/tables.list.lock",
            "/r/.git/reftable/0x000000000001-0x000000000002-5faa32ce.ref.lock",
        ] {
            assert_eq!(of(&main, path), lock(path), "{path}");
            assert_eq!(of(&linked, path), lock(path), "{path}");
        }
        for path in [
            "/r/.git/worktrees/feature/reftable/tables.list.lock",
            "/r/.git/worktrees/feature/reftable/0x000000000001-0x000000000003-f4d20476.ref.lock",
        ] {
            assert_eq!(of(&linked, path), lock(path), "{path}");
        }
    }

    #[test]
    fn a_bare_repository_s_linked_worktree_sees_worktrees_come_and_go() {
        let layout = Layout {
            root: PathBuf::from("/w/one"),
            git_dir: PathBuf::from("/r.git/worktrees/one"),
            common_dir: PathBuf::from("/r.git"),
        };
        for path in [
            "/r.git/worktrees",
            "/r.git/worktrees/two",
            "/r.git/worktrees/two/gitdir",
            "/r.git/worktrees/two/locked",
        ] {
            assert_eq!(of(&layout, path), Touched::Area(Area::Worktrees), "{path}");
        }
        assert_eq!(of(&layout, "/r.git/worktrees/two/HEAD"), IGNORED);
        assert_eq!(
            of(&layout, "/r.git/worktrees/one/HEAD"),
            Touched::Area(Area::Refs)
        );
    }

    #[test]
    fn only_remote_tracking_refs_and_tags_are_what_a_fetch_writes() {
        for layout in [main_layout(), linked_layout()] {
            for path in [
                "/r/.git/refs/remotes/origin/main",
                "/r/.git/refs/remotes/origin/topic/a",
                "/r/.git/refs/remotes/origin/main.lock",
                "/r/.git/refs/tags/v1",
                "/r/.git/refs/tags/v1.lock",
            ] {
                assert!(fetched(&layout, Path::new(path)), "{path}");
            }
            for path in [
                "/r/.git/refs/heads/main",
                "/r/.git/refs/stash",
                "/r/.git/logs/refs/stash",
                "/r/.git/refs/remotes",
                "/r/.git/refs/tags",
                "/r/.git/HEAD",
                "/r/.git/packed-refs",
                "/r/.git/index",
                "/r/.git/worktrees/feature/HEAD",
                "/w/feature/refs/tags/v1",
            ] {
                assert!(!fetched(&layout, Path::new(path)), "{path}");
            }
        }
    }

    #[test]
    fn a_nested_repository_git_dir_is_not_the_outer_worktree() {
        let layout = main_layout();
        for path in [
            "/r/vendor/lib/.git/index",
            "/r/vendor/lib/.git/refs/heads/main",
            "/r/vendor/lib/.git",
            "/r/inner/.git/HEAD",
        ] {
            assert_eq!(of(&layout, path), Touched::Ignored, "{path}");
        }
        // Only the disk tells a nested repository's files from the outer ones.
        assert_eq!(
            of(&layout, "/r/vendor/lib/src.c"),
            file("/r/vendor/lib/src.c")
        );
        let nested = Layout {
            root: PathBuf::from("/r/vendor/lib"),
            git_dir: PathBuf::from("/r/vendor/lib/.git"),
            common_dir: PathBuf::from("/r/vendor/lib/.git"),
        };
        assert_eq!(
            of(&nested, "/r/vendor/lib/.git/index"),
            Touched::Area(Area::Index)
        );
        assert_eq!(of(&nested, "/r/src/main.rs"), Touched::Ignored);
    }

    #[test]
    fn a_layout_covers_its_worktree_and_both_git_dirs() {
        let linked = linked_layout();
        assert!(linked.covers(Path::new("/w/feature/a")));
        assert!(linked.covers(Path::new("/r/.git/refs/heads/main")));
        assert!(linked.covers(Path::new("/r/.git/worktrees/feature/HEAD")));
        assert!(!linked.covers(Path::new("/r/src")));
        assert!(!linked.covers(Path::new("/w/feature2/a")));
        assert!(!linked.is_main());
        assert!(main_layout().is_main());
    }
}
