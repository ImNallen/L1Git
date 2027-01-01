use crate::{
    Base, Branch, Commit, Comparison, ErrorKind, Head, Remote, RepositoryError, RepositoryRefs,
    RepositorySnapshot, Squash, Stash, Submodule, Tag, Worktree,
    git::{self, Deadline, LocalRead},
    remotes,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    panic,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    thread,
};

mod commit_graph;
mod compare;
mod search;
mod squashes;

pub use compare::{LINE_STATS_LIMIT, commit_detail, file_patch, line_stats};
pub(crate) use compare::{
    change_status, commit_detail_within, file_patch_within, line_stats_within, text_patch,
    unavailable_commit, verify_commit,
};
pub(crate) use search::search_history_within;
pub use search::{HISTORY_MATCH_LIMIT, search_history};
use squashes::squashes;

pub const HISTORY_PAGE: usize = 1_000;
pub(crate) const PATCH_LIMIT: usize = 1024 * 1024;
pub(crate) const COMMIT_FORMAT: &str = "--format=%H%x00%P%x00%s%x00%an%x00%ae%x00%at";

pub(crate) fn root(path: &str, deadline: Deadline) -> Result<PathBuf, RepositoryError> {
    let path = Path::new(path).canonicalize().map_err(|_| {
        RepositoryError::new(
            ErrorKind::MissingPath,
            "This directory is missing or inaccessible. Choose an existing repository folder.",
        )
    })?;
    if !path.is_dir() {
        return Err(RepositoryError::new(
            ErrorKind::NotRepository,
            "Choose a repository directory, not a file.",
        ));
    }
    let found = git::run(
        &path,
        &["rev-parse", "--is-bare-repository", "--show-toplevel"],
        deadline,
    )?;
    if !found.status.success() && found.stdout.is_empty() {
        return Err(RepositoryError::new(
            ErrorKind::NotRepository,
            "This folder is not inside a Git repository. Choose a repository or one of its subfolders.",
        ));
    }
    let (bare, top) = match found.stdout.iter().position(|byte| *byte == b'\n') {
        Some(end) => (&found.stdout[..end], &found.stdout[end + 1..]),
        None => (found.stdout.as_slice(), [].as_slice()),
    };
    if bare == b"true" {
        return Err(RepositoryError::new(
            ErrorKind::BareRepository,
            "Bare repositories are not supported yet. Choose a working copy of this repository.",
        ));
    }
    // Inside a `.git` directory there is no top level, and this reports why.
    let top = if found.status.success() {
        top.to_vec()
    } else {
        git::read(&path, &["rev-parse", "--show-toplevel"], deadline)?
    };
    let top = std::str::from_utf8(top.strip_suffix(b"\n").unwrap_or(&top))
        .map_err(|_| non_utf8_repository())?;
    canonical(top)
}

pub(crate) fn utf8(path: &Path) -> Result<String, RepositoryError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(non_utf8_repository)
}

fn non_utf8_repository() -> RepositoryError {
    RepositoryError::new(
        ErrorKind::UnsupportedPath,
        "Repository paths must be valid UTF-8.",
    )
}

pub(crate) fn unchanged_path(comparison: &Comparison) -> RepositoryError {
    RepositoryError::new(
        ErrorKind::UnchangedPath,
        if matches!(comparison.base, Base::FirstParent {}) {
            "This file did not change in the selected commit. Choose one of its changed paths."
        } else {
            "This file is the same at both ends of the comparison. Choose one of its changed paths."
        },
    )
}

pub(crate) fn non_utf8_path() -> RepositoryError {
    RepositoryError::new(
        ErrorKind::UnsupportedPath,
        "L1 Git cannot open diffs for file names that are not valid UTF-8.",
    )
}

pub(crate) fn display_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Repository".into())
}

pub(crate) fn canonical(path: &str) -> Result<PathBuf, RepositoryError> {
    Path::new(path).canonicalize().map_err(|_| {
        RepositoryError::new(
            ErrorKind::MissingPath,
            "The repository moved while opening. Choose its current folder.",
        )
    })
}

pub(crate) fn head(path: &Path, deadline: Deadline) -> Result<Head, RepositoryError> {
    let (symbolic, target) = thread::scope(|scope| {
        let symbolic =
            scope.spawn(|| git::run(path, &["symbolic-ref", "--quiet", "HEAD"], deadline));
        let target = git::run(path, &["rev-parse", "--verify", "HEAD^{commit}"], deadline);
        (joined(symbolic), target)
    });
    let (symbolic, target) = (symbolic?, target?);
    match (symbolic.status.success(), target.status.success()) {
        (true, true) => Ok(Head::Attached {
            reference: git::line(&symbolic.stdout),
            oid: git::line(&target.stdout),
        }),
        (true, false) => Ok(Head::Unborn {
            reference: git::line(&symbolic.stdout),
        }),
        (false, true) => Ok(Head::Detached {
            oid: git::line(&target.stdout),
        }),
        (false, false) => Err(RepositoryError::new(
            ErrorKind::GitFailed,
            "HEAD is unreadable. Repair the repository's HEAD and refresh.",
        )),
    }
}

fn branches(output: &[u8], remote_names: &[&str]) -> Result<Vec<Branch>, RepositoryError> {
    let mut branches = Vec::new();
    for row in output
        .split(|byte| *byte == b'\n')
        .filter(|row| !row.is_empty())
    {
        let fields: Vec<_> = row.split(|byte| *byte == 0).collect();
        let [reference, oid, upstream, symbolic] = fields.as_slice() else {
            return Err(git::malformed());
        };
        if reference.starts_with(b"refs/remotes/") && !symbolic.is_empty() {
            continue;
        }
        let reference = git::text(reference);
        let oid = git::text(oid);
        if let Some(name) = reference.strip_prefix("refs/heads/") {
            branches.push(Branch::Local {
                name: name.into(),
                reference,
                oid,
                upstream: if upstream.is_empty() {
                    None
                } else {
                    Some(git::text(upstream))
                },
            });
        } else if let Some(name) = reference.strip_prefix("refs/remotes/") {
            let remote = remote_names
                .iter()
                .filter(|remote| {
                    name.strip_prefix(**remote)
                        .is_some_and(|suffix| suffix.starts_with('/'))
                })
                .max_by_key(|remote| remote.len());
            branches.push(Branch::Remote {
                name: name.into(),
                reference,
                oid,
                remote: remote
                    .map(|s| (*s).into())
                    .unwrap_or_else(|| "Unconfigured remote".into()),
            });
        }
    }
    Ok(branches)
}

fn tags(path: &Path, deadline: Deadline) -> Result<Vec<Tag>, RepositoryError> {
    let output = git::read(
        path,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(tag)%00%(*objectname)%00%(*objecttype)",
            "refs/tags/",
        ],
        deadline,
    )?;
    let mut tags = Vec::new();
    for row in output
        .split(|byte| *byte == b'\n')
        .filter(|row| !row.is_empty())
    {
        let fields: Vec<_> = row.split(|byte| *byte == 0).collect();
        let [reference, oid, kind, tag_name, peeled, peeled_kind] = fields.as_slice() else {
            return Err(git::malformed());
        };
        let object = git::text(oid);
        let annotated =
            *kind == b"tag" && reference.strip_prefix(b"refs/tags/".as_slice()) == Some(*tag_name);
        let (oid, kind) = if peeled.is_empty() {
            (oid, kind)
        } else {
            (peeled, peeled_kind)
        };
        let reference = git::text(reference);
        let oid = match *kind {
            b"commit" => git::text(oid),
            _ => continue,
        };
        let Some(name) = reference.strip_prefix("refs/tags/") else {
            return Err(git::malformed());
        };
        tags.push(Tag {
            name: name.into(),
            oid,
            object,
            annotated,
            reference,
        });
    }
    Ok(tags)
}

pub(crate) fn peel_to_commit(
    path: &Path,
    reference: &str,
    deadline: Deadline,
) -> Result<Option<String>, RepositoryError> {
    let output = git::run(
        path,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{reference}^{{commit}}"),
        ],
        deadline,
    )?;
    Ok(output.status.success().then(|| git::line(&output.stdout)))
}

/// One record of `git worktree list --porcelain -z`, the only parser of
/// that output.
pub(crate) struct WorktreeRecord {
    /// The path as Git prints it.
    pub(crate) listed: String,
    /// `listed` canonicalized, or `None` when the folder is missing.
    pub(crate) root: Option<PathBuf>,
    /// `None` for a bare repository, or a missing folder whose HEAD Git
    /// could not read.
    pub(crate) head: Option<Head>,
    /// Git lists the main worktree first.
    pub(crate) main: bool,
    /// The lock reason, empty for a lock with none.
    pub(crate) locked: Option<String>,
    pub(crate) prunable: bool,
}

impl WorktreeRecord {
    /// The branch HEAD names, born or not.
    pub(crate) fn branch(&self) -> Option<&str> {
        match self.head.as_ref()? {
            Head::Attached { reference, .. } | Head::Unborn { reference } => Some(reference),
            Head::Detached { .. } => None,
        }
    }

    pub(crate) fn name(&self) -> String {
        display_name(self.root.as_deref().unwrap_or(Path::new(&self.listed)))
    }
}

pub(crate) fn worktree_records(
    root: &Path,
    deadline: Deadline,
) -> Result<Vec<WorktreeRecord>, RepositoryError> {
    let output = git::read(root, &["worktree", "list", "--porcelain", "-z"], deadline)?;
    let fields: Vec<_> = output.split(|byte| *byte == 0).collect();
    fields
        .split(|field| field.is_empty())
        .filter(|record| !record.is_empty())
        .enumerate()
        .map(|(index, record)| {
            let (mut listed, mut oid, mut reference) = (None, None, None);
            let (mut bare, mut locked, mut prunable) = (false, None, false);
            for field in record {
                if let Some(value) = field.strip_prefix(b"worktree ") {
                    listed = Some(git::text(value));
                } else if let Some(value) = field.strip_prefix(b"HEAD ") {
                    oid = Some(git::text(value));
                } else if let Some(value) = field.strip_prefix(b"branch ") {
                    reference = Some(git::text(value));
                } else if *field == b"bare" {
                    bare = true;
                } else if *field == b"locked" {
                    locked = Some(String::new());
                } else if let Some(reason) = field.strip_prefix(b"locked ") {
                    locked = Some(git::text(reason));
                } else if field.starts_with(b"prunable") {
                    prunable = true;
                }
            }
            let listed = listed.ok_or_else(git::malformed)?;
            let head = match (oid, reference) {
                (None, _) if bare || prunable => None,
                (None, _) => return Err(git::malformed()),
                (Some(oid), Some(reference)) if oid.bytes().all(|byte| byte == b'0') => {
                    Some(Head::Unborn { reference })
                }
                (Some(oid), Some(reference)) => Some(Head::Attached { reference, oid }),
                (Some(oid), None) => Some(Head::Detached { oid }),
            };
            Ok(WorktreeRecord {
                root: Path::new(&listed).canonicalize().ok(),
                listed,
                head,
                main: index == 0,
                locked,
                prunable,
            })
        })
        .collect()
}

pub(super) fn worktrees(root: &Path, deadline: Deadline) -> Result<Vec<Worktree>, RepositoryError> {
    Ok(worktree_records(root, deadline)?
        .into_iter()
        .filter(|record| !record.prunable)
        .filter_map(|record| {
            let name = record.name();
            let (Some(path), Some(head)) = (record.root, record.head) else {
                return None;
            };
            Some(Worktree {
                name,
                current: path == root,
                root: path.to_string_lossy().into_owned(),
                head,
                main: record.main,
            })
        })
        .collect())
}

pub(crate) fn parse_commits(output: &[u8]) -> Result<Vec<Commit>, RepositoryError> {
    let output = output.strip_suffix(&[0]).unwrap_or(output);
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let fields: Vec<_> = output.split(|byte| *byte == 0).collect();
    let mut records = fields.chunks_exact(6);
    let commits = records
        .by_ref()
        .map(|fields| {
            let [oid, parents, subject, author, email, timestamp] = fields else {
                return Err(git::malformed());
            };
            Ok(Commit {
                oid: git::text(oid),
                parents: git::text(parents)
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect(),
                subject: git::text(subject),
                author: git::text(author),
                email: git::text(email),
                timestamp: git::text(timestamp).parse().map_err(|_| git::malformed())?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !records.remainder().is_empty() {
        return Err(git::malformed());
    }
    Ok(commits)
}

fn read_refs(
    root: &Path,
    deadline: Deadline,
) -> Result<(RepositoryRefs, Vec<Remote>), RepositoryError> {
    let (head, remotes, listed, tags, stashes, submodules) = thread::scope(|scope| {
        let head = scope.spawn(|| head(root, deadline));
        let listed = scope.spawn(|| {
            git::read(
                root,
                &[
                    "for-each-ref",
                    "--sort=refname",
                    "--format=%(refname)%00%(objectname)%00%(upstream)%00%(symref)",
                    "refs/heads/",
                    "refs/remotes/",
                ],
                deadline,
            )
        });
        let tags = scope.spawn(|| tags(root, deadline));
        let stashes = scope.spawn(|| stashes(root, deadline));
        let submodules = scope.spawn(|| submodules(root, deadline));
        let remotes = remotes::read(root, deadline);
        (
            joined(head),
            remotes,
            joined(listed),
            joined(tags),
            joined(stashes),
            joined(submodules),
        )
    });
    let head = head?;
    let remotes = remotes?;
    let names = remotes
        .iter()
        .map(|remote| remote.name.as_str())
        .collect::<Vec<_>>();
    let branches = branches(&listed?, &names)?;
    let name = display_name(root);
    let root = utf8(root)?;
    let refs = RepositoryRefs {
        root,
        name,
        head,
        branches,
        tags: tags?,
        stashes: stashes.unwrap_or_default(),
        submodules: submodules.unwrap_or_default(),
    };
    Ok((refs, remotes))
}

pub fn refs(path: &str) -> Result<RepositoryRefs, RepositoryError> {
    refs_within(path, Deadline::of(LocalRead::Refs))
}

pub(crate) fn refs_within(
    path: &str,
    deadline: Deadline,
) -> Result<RepositoryRefs, RepositoryError> {
    Ok(read_refs(&root(path, deadline)?, deadline)?.0)
}

fn stashes(root: &Path, deadline: Deadline) -> Result<Vec<Stash>, RepositoryError> {
    let output = git::read(
        root,
        &["stash", "list", "-z", "--format=%H%x00%gd%x00%gs%x00%at"],
        deadline,
    )?;
    let output = output.strip_suffix(&[0]).unwrap_or(&output);
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let fields: Vec<_> = output.split(|byte| *byte == 0).collect();
    let mut records = fields.chunks_exact(4);
    let stashes = records
        .by_ref()
        .map(|fields| {
            let [oid, name, message, timestamp] = fields else {
                return Err(git::malformed());
            };
            Ok(Stash {
                name: git::text(name),
                oid: git::text(oid),
                message: git::text(message),
                timestamp: git::text(timestamp).parse().map_err(|_| git::malformed())?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !records.remainder().is_empty() {
        return Err(git::malformed());
    }
    Ok(stashes)
}

/// Lists the gitlinks in the index that `.gitmodules` maps. `git submodule
/// status` would fail the whole read on one unmapped gitlink.
fn submodules(root: &Path, deadline: Deadline) -> Result<Vec<Submodule>, RepositoryError> {
    // A sparse checkout can leave `.gitmodules` only in the index.
    let source = if root.join(".gitmodules").is_file() {
        "--file=.gitmodules"
    } else {
        "--blob=:.gitmodules"
    };
    let mapped = git::run(
        root,
        &[
            "config",
            source,
            "-z",
            "--get-regexp",
            r"^submodule\..*\.path$",
        ],
        deadline,
    )?;
    if !mapped.status.success() {
        return Ok(Vec::new());
    }
    let paths: Vec<_> = mapped
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            let start = entry.iter().position(|byte| *byte == b'\n')? + 1;
            Some(git::text(&entry[start..]))
        })
        .collect();
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let pathspecs: Vec<_> = paths
        .iter()
        .map(|path| format!(":(literal){path}"))
        .collect();
    let mut args = vec!["ls-files", "-z", "--stage", "--"];
    args.extend(pathspecs.iter().map(String::as_str));
    let mut submodules = Vec::new();
    for entry in git::read(root, &args, deadline)?
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let entry = git::text(entry);
        let Some((fields, path)) = entry.split_once('\t') else {
            return Err(git::malformed());
        };
        let [mode, oid, stage] = fields.split(' ').collect::<Vec<_>>()[..] else {
            return Err(git::malformed());
        };
        // A conflicted path has no stage 0, and stage 2 is what HEAD records.
        let mapped = paths.iter().any(|mapped| mapped == path);
        if mode == "160000" && (stage == "0" || stage == "2") && mapped {
            submodules.push(Submodule {
                path: path.into(),
                oid: oid.into(),
            });
        }
    }
    Ok(submodules)
}

pub fn snapshot(path: &str) -> Result<RepositorySnapshot, RepositoryError> {
    snapshot_with_history(path, HISTORY_PAGE)
}

/// Loads the newest `history` commits in topological order, so a larger
/// `history` extends the same list.
pub fn snapshot_with_history(
    path: &str,
    history: usize,
) -> Result<RepositorySnapshot, RepositoryError> {
    snapshot_within(path, history, Deadline::of(LocalRead::Snapshot))
}

/// Everything History depends on. Commit IDs hash their content, so the
/// same walk from the same refs always lists the same commits.
#[derive(PartialEq)]
struct HistoryKey {
    args: Vec<String>,
    head: Head,
    detached: Vec<String>,
    branches: Vec<Branch>,
    tags: Vec<Tag>,
}

#[derive(Clone)]
struct History {
    commits: Vec<Commit>,
    squashes: Vec<Squash>,
    truncated: bool,
}

/// The latest History of each repository, reused until a ref moves.
static HISTORIES: Mutex<BTreeMap<PathBuf, (HistoryKey, History)>> = Mutex::new(BTreeMap::new());

pub(crate) fn snapshot_within(
    path: &str,
    history: usize,
    deadline: Deadline,
) -> Result<RepositorySnapshot, RepositoryError> {
    let root = root(path, deadline)?;
    let (refs, worktrees, shallow) = thread::scope(|scope| {
        let worktrees = scope.spawn(|| worktrees(&root, deadline));
        let shallow =
            scope.spawn(|| git::read(&root, &["rev-parse", "--is-shallow-repository"], deadline));
        (
            read_refs(&root, deadline),
            joined(worktrees),
            joined(shallow),
        )
    });
    let (
        RepositoryRefs {
            root: root_text,
            name,
            head,
            branches,
            tags,
            stashes,
            submodules,
        },
        remotes,
    ) = refs?;
    let worktrees = worktrees?;
    let graph = commit_graph::ready(&root, deadline)?;
    let limit = format!("--max-count={}", history.saturating_add(1));
    let mut args = vec!["log", COMMIT_FORMAT, "-z", &limit];
    args.extend(history_walk(&head, &worktrees, Tags::Outside, graph));
    args.push("--");
    // Deepening a shallow clone adds history without moving a ref.
    let reusable = shallow.is_ok_and(|output| output == b"false\n");
    let key = HistoryKey {
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        head: head.clone(),
        detached: detached_heads(&worktrees).map(str::to_owned).collect(),
        branches: branches.clone(),
        tags: tags.clone(),
    };
    let cached = HISTORIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&root)
        .filter(|(cached, _)| reusable && *cached == key)
        .map(|(_, loaded)| loaded.clone());
    let History {
        commits,
        squashes,
        truncated,
    } = match cached {
        Some(loaded) => loaded,
        None => {
            let outside = outside_tags(&root, &head, &branches, &tags, &worktrees, deadline)?;
            let starts = history_starts(&head, &worktrees, &outside);
            let mut commits = if graph {
                parse_commits(&git::read_with_input(&root, &args, starts, deadline)?)?
            } else {
                read_without_graph(&root, &head, &worktrees, starts, history, deadline)?
            };
            let truncated = commits.len() > history;
            commits.truncate(history);
            // A partial clone lacks the blobs to diff, so it shows no squash merges.
            let squashes = squashes(&root, &commits, deadline);
            let reusable = reusable && squashes.is_ok();
            let loaded = History {
                commits,
                squashes: squashes.unwrap_or_default(),
                truncated,
            };
            if reusable {
                HISTORIES
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(root.clone(), (key, loaded.clone()));
            }
            loaded
        }
    };
    Ok(RepositorySnapshot {
        root: root_text,
        name,
        head,
        branches,
        tags,
        stashes,
        submodules,
        worktrees,
        remotes,
        commits,
        squashes,
        history_truncated: truncated,
    })
}

/// Which tags History starts from.
enum Tags {
    /// Every tag, as `--tags`.
    All,
    /// Only the tags outside every other start, read on stdin.
    Outside,
}

/// Reads the newest `history` commits without a commit-graph. Git's
/// `--topo-order` would parse every reachable commit first, so this reads a
/// date-ordered window, sorts it the way Git sorts `--topo-order`, and doubles
/// the window until that first page stops changing.
fn read_without_graph(
    root: &Path,
    head: &Head,
    worktrees: &[Worktree],
    starts: Vec<u8>,
    history: usize,
    deadline: Deadline,
) -> Result<Vec<Commit>, RepositoryError> {
    let want = history.saturating_add(1);
    let mut window = want.max(1);
    let mut previous: Option<Vec<String>> = None;
    loop {
        let limit = format!("--max-count={window}");
        let mut args = vec!["log", COMMIT_FORMAT, "-z", &limit];
        args.extend(history_walk(head, worktrees, Tags::Outside, false));
        args.push("--");
        let loaded = parse_commits(&git::read_with_input(
            root,
            &args,
            starts.clone(),
            deadline,
        )?)?;
        let complete = loaded.len() < window;
        let sorted = topological(loaded)?;
        let page: Vec<String> = sorted
            .iter()
            .take(want)
            .map(|commit| commit.oid.clone())
            .collect();
        if complete || previous.as_ref() == Some(&page) && !page_open(&sorted, want) {
            return Ok(sorted);
        }
        previous = Some(page);
        window = window.checked_mul(2).ok_or_else(git::malformed)?;
    }
}

/// Sorts commits the way `git log --topo-order` does: no parent before its
/// children, and a parent becomes ready only after every child in the list
/// has been taken. The ready list is last-in, first-out, and the first tips
/// stay in the order Git listed them.
fn topological(commits: Vec<Commit>) -> Result<Vec<Commit>, RepositoryError> {
    let positions: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(position, commit)| (commit.oid.as_str(), position))
        .collect();
    let mut indegree = vec![1_usize; commits.len()];
    for commit in &commits {
        for parent in &commit.parents {
            if let Some(&parent) = positions.get(parent.as_str()) {
                indegree[parent] += 1;
            }
        }
    }
    let mut stack: Vec<usize> = indegree
        .iter()
        .enumerate()
        .filter_map(|(index, degree)| (*degree == 1).then_some(index))
        .collect();
    stack.reverse();
    let mut order = Vec::with_capacity(commits.len());
    while let Some(index) = stack.pop() {
        for parent in &commits[index].parents {
            let Some(parent) = positions.get(parent.as_str()).copied() else {
                continue;
            };
            if indegree[parent] == 0 {
                continue;
            }
            indegree[parent] -= 1;
            if indegree[parent] == 1 {
                stack.push(parent);
            }
        }
        indegree[index] = 0;
        order.push(index);
    }
    if order.len() != commits.len() {
        return Err(git::malformed());
    }
    let mut slots: Vec<Option<Commit>> = commits.into_iter().map(Some).collect();
    order
        .into_iter()
        .map(|index| slots[index].take().ok_or_else(git::malformed))
        .collect()
}

/// Whether a commit outside the window could still enter the first `want`
/// places. That can happen when every child seen so far is already in that
/// page.
fn page_open(sorted: &[Commit], want: usize) -> bool {
    let page: HashSet<&str> = sorted
        .iter()
        .take(want)
        .map(|commit| commit.oid.as_str())
        .collect();
    let inside: HashSet<&str> = sorted.iter().map(|commit| commit.oid.as_str()).collect();
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for commit in sorted {
        for parent in &commit.parents {
            children
                .entry(parent.as_str())
                .or_default()
                .push(commit.oid.as_str());
        }
    }
    sorted.iter().take(want).any(|commit| {
        commit.parents.iter().any(|parent| {
            !inside.contains(parent.as_str())
                && children
                    .get(parent.as_str())
                    .is_some_and(|kids| kids.iter().all(|kid| page.contains(kid)))
        })
    })
}

/// The `git log` arguments that walk History: newest first in topological
/// order, from every branch, remote branch and tag, HEAD unless it is unborn,
/// and each detached worktree's HEAD. With `Tags::Outside` the walk reads
/// the tags, HEAD and the detached heads on stdin, from `history_starts`.
/// `topo` is false when the caller will sort a date-ordered window itself.
///
/// Search walks the same way, so a match's position is its index in the
/// snapshot's commits. A tag inside another start's history adds no commit,
/// and Git sorts the starts by date before it walks, so dropping that tag
/// keeps the order. `--topo-order` first walks down to its oldest start,
/// though, so an old release tag costs a walk of nearly every commit.
fn history_walk<'a>(
    head: &Head,
    worktrees: &'a [Worktree],
    tags: Tags,
    topo: bool,
) -> Vec<&'a str> {
    let mut args = Vec::new();
    if topo {
        args.push("--topo-order");
    }
    args.extend(["--branches", "--remotes"]);
    if let Tags::Outside = tags {
        args.push("--stdin");
        return args;
    }
    args.push("--tags");
    if !matches!(head, Head::Unborn { .. }) {
        args.push("HEAD");
    }
    args.extend(detached_heads(worktrees));
    args
}

fn detached_heads(worktrees: &[Worktree]) -> impl Iterator<Item = &str> {
    worktrees
        .iter()
        .filter_map(|worktree| match &worktree.head {
            Head::Detached { oid } => Some(oid.as_str()),
            _ => None,
        })
}

/// The stdin of a `Tags::Outside` walk, in the order `--tags`, HEAD and the
/// detached heads come in on its command line.
fn history_starts(head: &Head, worktrees: &[Worktree], outside: &[&str]) -> Vec<u8> {
    let head = (!matches!(head, Head::Unborn { .. })).then_some("HEAD");
    let mut input = Vec::new();
    for start in outside
        .iter()
        .copied()
        .chain(head)
        .chain(detached_heads(worktrees))
    {
        input.extend_from_slice(start.as_bytes());
        input.push(b'\n');
    }
    input
}

/// How many commits one `for-each-ref` checks tags against. Windows limits a
/// command line to 32,767 characters, and each takes 52.
const TIPS_PER_READ: usize = 256;

/// The commits of the tags that no branch, remote branch, HEAD or detached
/// HEAD reaches, in refname order as `--tags` lists them.
fn outside_tags<'a>(
    root: &Path,
    head: &'a Head,
    branches: &'a [Branch],
    tags: &'a [Tag],
    worktrees: &'a [Worktree],
    deadline: Deadline,
) -> Result<Vec<&'a str>, RepositoryError> {
    let head = match head {
        Head::Attached { oid, .. } | Head::Detached { oid } => Some(oid.as_str()),
        Head::Unborn { .. } => None,
    };
    let mut tips: Vec<&str> = branches
        .iter()
        .map(|branch| match branch {
            Branch::Local { oid, .. } | Branch::Remote { oid, .. } => oid.as_str(),
        })
        .chain(head)
        .chain(detached_heads(worktrees))
        .collect();
    tips.sort_unstable();
    tips.dedup();
    let mut outside: Vec<&Tag> = tags.iter().collect();
    for chunk in tips.chunks(TIPS_PER_READ) {
        if outside.is_empty() {
            break;
        }
        let flags: Vec<String> = chunk
            .iter()
            .map(|tip| format!("--no-merged={tip}"))
            .collect();
        let mut args = vec!["for-each-ref", "--format=%(refname)"];
        args.extend(flags.iter().map(String::as_str));
        args.push("refs/tags/");
        let output = git::read(root, &args, deadline)?;
        let unmerged: HashSet<&[u8]> = output
            .split(|byte| *byte == b'\n')
            .filter(|row| !row.is_empty())
            .collect();
        outside.retain(|tag| unmerged.contains(tag.reference.as_bytes()));
    }
    Ok(outside.into_iter().map(|tag| tag.oid.as_str()).collect())
}

pub(super) fn joined<T>(handle: thread::ScopedJoinHandle<'_, T>) -> T {
    handle
        .join()
        .unwrap_or_else(|payload| panic::resume_unwind(payload))
}
