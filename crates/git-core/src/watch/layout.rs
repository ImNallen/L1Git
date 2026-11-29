use super::classify::Layout;
use crate::{
    Coordinator, ErrorKind, RepositoryError,
    git::{self, LocalRead},
    repository,
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

/// Asks Git where the worktree at `root` keeps its Git dirs.
pub(super) fn resolve(
    coordinator: &Coordinator,
    root: &str,
    stop: &dyn Fn() -> bool,
) -> Result<Layout, RepositoryError> {
    let output = git::run_until(
        Path::new(root),
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ],
        None,
        coordinator.deadline(LocalRead::Watch),
        stop,
    )?;
    if !output.status.success() {
        return Err(RepositoryError::new(
            ErrorKind::NotRepository,
            "It is not a worktree of a Git repository.",
        ));
    }
    let text = git::text(&output.stdout);
    let [top, git_dir, common_dir] = text.lines().collect::<Vec<_>>()[..] else {
        return Err(git::malformed());
    };
    Ok(Layout {
        root: repository::canonical(top)?,
        git_dir: repository::canonical(git_dir)?,
        common_dir: repository::canonical(common_dir)?,
    })
}

/// Whether any of `files` changed the working tree as Git sees it: it lies
/// outside every nested repository and Git does not ignore it. A tracked file
/// never counts as ignored. A check that fails counts as a change.
///
/// Git first checks each folder that holds a changed path. A folder Git
/// ignores holds no tracked file, so nothing below it changed the working
/// tree, and only the paths in other folders are checked one by one. A burst
/// inside an ignored `node_modules/` costs one check per folder.
pub(super) fn files_changed(
    coordinator: &Coordinator,
    layout: &Layout,
    files: &BTreeSet<PathBuf>,
    stop: &dyn Fn() -> bool,
) -> bool {
    let mut repositories = HashMap::new();
    let mut candidates = Vec::new();
    for path in files {
        let Ok(inside) = path.strip_prefix(&layout.root) else {
            continue;
        };
        if inside.as_os_str().is_empty() {
            return true;
        }
        if in_nested_repository(&layout.root, path, &mut repositories) {
            continue;
        }
        let Some(inside) = slashed(inside) else {
            return true;
        };
        candidates.push(inside);
    }
    // A trailing slash tells Git the path is a folder, even one that is gone.
    let folders: BTreeSet<String> = candidates
        .iter()
        .filter_map(|candidate| folder_of(candidate))
        .map(|folder| format!("{folder}/"))
        .collect();
    let ignored_folders = match ignored(coordinator, layout, &folders, stop) {
        Some(ignored) => ignored,
        None => return true,
    };
    let rest: BTreeSet<String> = candidates
        .into_iter()
        .filter(|candidate| {
            folder_of(candidate)
                .is_none_or(|folder| !ignored_folders.contains(format!("{folder}/").as_bytes()))
        })
        .collect();
    match ignored(coordinator, layout, &rest, stop) {
        Some(ignored) => rest
            .iter()
            .any(|candidate| !ignored.contains(candidate.as_bytes())),
        None => true,
    }
}

/// The folder below the root that holds `path`, as Git spells it.
fn folder_of(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(folder, _)| folder)
}

/// Which of `paths`, as Git spells them below the root, Git ignores, or
/// `None` when the check fails.
fn ignored(
    coordinator: &Coordinator,
    layout: &Layout,
    paths: &BTreeSet<String>,
    stop: &dyn Fn() -> bool,
) -> Option<HashSet<Vec<u8>>> {
    if paths.is_empty() {
        return Some(HashSet::new());
    }
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let checked = git::run_until(
        &layout.root,
        &["check-ignore", "-z", "--stdin"],
        Some(input),
        coordinator.deadline(LocalRead::Watch),
        stop,
    )
    .ok()?;
    if !matches!(checked.status.code(), Some(0 | 1)) {
        return None;
    }
    Some(
        checked
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(<[u8]>::to_vec)
            .collect(),
    )
}

/// Whether a folder between `root` and `path` holds a `.git`: a nested
/// repository, a submodule, or a linked worktree placed inside this one.
fn in_nested_repository(root: &Path, path: &Path, seen: &mut HashMap<PathBuf, bool>) -> bool {
    for folder in path.ancestors().skip(1) {
        if folder == root || !folder.starts_with(root) {
            return false;
        }
        let nested = *seen
            .entry(folder.to_owned())
            .or_insert_with(|| folder.join(".git").symlink_metadata().is_ok());
        if nested {
            return true;
        }
    }
    false
}

/// A path below the root as Git spells it, with `/` between names.
fn slashed(inside: &Path) -> Option<String> {
    let names: Option<Vec<&str>> = inside.iter().map(|name| name.to_str()).collect();
    Some(names?.join("/"))
}

/// The folders under `root` that Git ignores as a whole, so a watch need not
/// walk into them.
#[cfg(any(target_os = "linux", test))]
pub(super) fn ignored_folders(
    coordinator: &Coordinator,
    root: &Path,
    stop: &dyn Fn() -> bool,
) -> HashSet<PathBuf> {
    let listed = git::run_until(
        root,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
        ],
        None,
        coordinator.deadline(LocalRead::Watch),
        stop,
    );
    let Ok(listed) = listed.map(|listed| listed.stdout) else {
        return HashSet::new();
    };
    listed
        .split(|byte| *byte == 0)
        .filter_map(|entry| entry.strip_suffix(b"/"))
        .filter_map(|folder| std::str::from_utf8(folder).ok())
        .map(|folder| root.join(folder))
        .collect()
}

/// The file Git reads ignore rules from besides `.gitignore` files and
/// `info/exclude`: `core.excludesFile`, or Git's default under the XDG
/// config folder. Its folder is canonicalized like the Git dirs, so an event
/// path matches it. `None` when Git cannot say or the folder is missing.
#[cfg(any(target_os = "linux", test))]
pub(super) fn excludes_file(
    coordinator: &Coordinator,
    root: &Path,
    stop: &dyn Fn() -> bool,
) -> Option<PathBuf> {
    let read = git::run_until(
        root,
        &["config", "--type=path", "--get", "core.excludesFile"],
        None,
        coordinator.deadline(LocalRead::Watch),
        stop,
    )
    .ok()?;
    let file = match read.status.code() {
        Some(0) => root.join(git::line(&read.stdout)),
        // Unset: Git reads `$XDG_CONFIG_HOME/git/ignore`, or
        // `$HOME/.config/git/ignore`.
        Some(1) => std::env::var_os("XDG_CONFIG_HOME")
            .filter(|home| !home.is_empty())
            .map(|home| PathBuf::from(home).join("git"))
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config/git"))
            })?
            .join("ignore"),
        _ => return None,
    };
    Some(file.parent()?.canonicalize().ok()?.join(file.file_name()?))
}

/// Every folder under `top` to watch one by one, skipping `.git`, nested
/// repositories, and `skip`, or `None` once there are more than `budget`.
#[cfg(any(target_os = "linux", test))]
pub(super) fn folders(top: &Path, skip: &HashSet<PathBuf>, budget: usize) -> Option<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut pending = vec![top.to_owned()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        if found.len() >= budget {
            return None;
        }
        found.push(folder);
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) || entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            if !skip.contains(&path) && path.join(".git").symlink_metadata().is_err() {
                pending.push(path);
            }
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use std::{fs, process::Command};

    fn git(root: &Path, args: &[&str]) {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let output = command
            .arg("-C")
            .arg(root)
            .args(args.iter().map(|arg| crate::watch::for_git(arg)))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repository(root: &Path) {
        fs::create_dir_all(root).unwrap();
        git(root, &["init", "--quiet", "--initial-branch=main"]);
        for (key, value) in [
            ("user.name", "Ada"),
            ("user.email", "ada@example.test"),
            ("commit.gpgSign", "false"),
            ("core.hooksPath", "/dev/null"),
        ] {
            git(root, &["config", key, value]);
        }
    }

    fn never() -> bool {
        false
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        coordinator: Coordinator,
    }

    /// A repository that ignores `target/` and `*.log`, tracks `kept.log`,
    /// and holds a nested repository at `vendor/lib`.
    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        repository(&root);
        fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
        fs::write(root.join("kept.log"), "tracked\n").unwrap();
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&root, &["add", "-f", ".gitignore", "kept.log", "a.txt"]);
        git(&root, &["commit", "--quiet", "-m", "Initial"]);
        fs::create_dir_all(root.join("target/debug/deps")).unwrap();
        fs::write(root.join("target/debug/deps/x.o"), "").unwrap();
        repository(&root.join("vendor/lib"));
        fs::write(root.join("vendor/lib/src.c"), "").unwrap();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        let coordinator = Coordinator::new(Limits::default(), temp.path().join("undo"));
        Fixture {
            _temp: temp,
            root,
            coordinator,
        }
    }

    fn changed(fixture: &Fixture, paths: &[&str]) -> bool {
        let layout = resolve(&fixture.coordinator, fixture.root.to_str().unwrap(), &never).unwrap();
        let files = paths.iter().map(|path| fixture.root.join(path)).collect();
        files_changed(&fixture.coordinator, &layout, &files, &never)
    }

    #[test]
    fn a_worktree_resolves_to_its_canonical_git_dirs() {
        let fixture = fixture();
        let layout = resolve(
            &fixture.coordinator,
            fixture.root.join("src").to_str().unwrap(),
            &never,
        )
        .unwrap();
        assert_eq!(layout.root, fixture.root);
        assert_eq!(layout.git_dir, fixture.root.join(".git"));
        assert!(layout.is_main());
        let linked = fixture.root.parent().unwrap().join("linked");
        git(
            &fixture.root,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "topic",
                linked.to_str().unwrap(),
            ],
        );
        let layout = resolve(&fixture.coordinator, linked.to_str().unwrap(), &never).unwrap();
        assert_eq!(layout.root, linked);
        assert_eq!(layout.common_dir, fixture.root.join(".git"));
        assert_eq!(layout.git_dir, fixture.root.join(".git/worktrees/linked"));
        let missing = fixture.root.parent().unwrap().join("missing");
        assert!(resolve(&fixture.coordinator, missing.to_str().unwrap(), &never).is_err());
        let plain = fixture.root.parent().unwrap().join("plain");
        fs::create_dir(&plain).unwrap();
        // A folder outside any repository, unless the temp dir sits in one.
        if let Ok(layout) = resolve(&fixture.coordinator, plain.to_str().unwrap(), &never) {
            assert_ne!(layout.root, plain);
        }
    }

    #[test]
    fn ignored_paths_and_nested_repositories_are_not_changes() {
        let fixture = fixture();
        assert!(!changed(&fixture, &[]));
        assert!(!changed(&fixture, &["target/debug/deps/x.o"]));
        assert!(!changed(&fixture, &["target"]));
        assert!(!changed(&fixture, &["target/debug"]));
        assert!(!changed(&fixture, &["target/gone/x.o"]));
        assert!(!changed(&fixture, &["build.log", "target/debug/deps/x.o"]));
        assert!(!changed(&fixture, &["vendor/lib/src.c"]));
        assert!(!changed(&fixture, &["vendor/lib/new/file.c"]));
        assert!(changed(&fixture, &["kept.log"]), "tracked beats ignored");
        assert!(changed(&fixture, &["a.txt"]));
        assert!(changed(&fixture, &["target/debug/deps/x.o", "new.txt"]));
        assert!(changed(&fixture, &["src/deep/removed.rs"]));
        assert!(
            changed(&fixture, &["vendor/lib"]),
            "a new nested repository"
        );
        assert!(changed(&fixture, &[""]), "the worktree itself");
        fs::create_dir_all(fixture.root.join("target/release")).unwrap();
        fs::write(fixture.root.join("target/release/kept.txt"), "tracked\n").unwrap();
        git(&fixture.root, &["add", "-f", "target/release/kept.txt"]);
        assert!(
            changed(&fixture, &["target/release/kept.txt"]),
            "tracked inside an ignored folder"
        );
        assert!(
            changed(
                &fixture,
                &["target/release/new.o", "target/release/kept.txt"]
            ),
            "a folder that holds a tracked file is not ignored as a whole"
        );
        assert!(!changed(&fixture, &["target/release/new.o"]));
    }

    #[test]
    fn a_burst_inside_an_ignored_folder_is_no_change() {
        let fixture = fixture();
        fs::write(
            fixture.root.join(".gitignore"),
            "target/\n*.log\nnode_modules/\n",
        )
        .unwrap();
        let mut paths = vec!["node_modules".to_owned()];
        for package in 0..300 {
            let folder = fixture.root.join(format!("node_modules/p{package}/lib"));
            fs::create_dir_all(&folder).unwrap();
            paths.push(format!("node_modules/p{package}"));
            paths.push(format!("node_modules/p{package}/lib"));
            for file in 0..100 {
                fs::write(folder.join(format!("f{file}.js")), "x").unwrap();
                paths.push(format!("node_modules/p{package}/lib/f{file}.js"));
            }
        }
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        assert!(!changed(&fixture, &paths));
        let mut with_edit = paths.clone();
        with_edit.push("a.txt");
        assert!(changed(&fixture, &with_edit));
        with_edit.pop();
        with_edit.push("src/deep/new.rs");
        assert!(changed(&fixture, &with_edit));
    }

    #[test]
    fn the_excludes_file_is_the_one_git_config_names() {
        let fixture = fixture();
        let file = fixture.root.parent().unwrap().join("ignore");
        git(
            &fixture.root,
            &["config", "core.excludesFile", file.to_str().unwrap()],
        );
        assert_eq!(
            excludes_file(&fixture.coordinator, &fixture.root, &never),
            Some(file)
        );
        let missing = fixture.root.join("missing/ignore");
        git(
            &fixture.root,
            &["config", "core.excludesFile", missing.to_str().unwrap()],
        );
        assert_eq!(
            excludes_file(&fixture.coordinator, &fixture.root, &never),
            None
        );
    }

    #[test]
    fn a_walk_skips_git_dirs_nested_repositories_and_ignored_folders() {
        let fixture = fixture();
        let ignored = ignored_folders(&fixture.coordinator, &fixture.root, &never);
        assert!(
            ignored.contains(&fixture.root.join("target")),
            "{ignored:?}"
        );
        let mut found = folders(&fixture.root, &ignored, 100).unwrap();
        found.sort();
        let expected: Vec<_> = ["", "src", "src/deep", "vendor"]
            .iter()
            .map(|folder| {
                if folder.is_empty() {
                    fixture.root.clone()
                } else {
                    fixture.root.join(folder)
                }
            })
            .collect();
        assert_eq!(found, expected);
        assert_eq!(folders(&fixture.root, &ignored, 3), None);
        assert_eq!(folders(&fixture.root, &ignored, 4).unwrap().len(), 4);
    }
}
