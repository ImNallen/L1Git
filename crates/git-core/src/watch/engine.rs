use super::{
    Area, Message, RepositoryChange,
    burst::{Batch, Burst},
    classify::{Layout, Touched, classify, fetched},
    layout,
    os::{Os, Seen, Watching, What},
};
use crate::{
    Coordinator, RepositoryError,
    sync::{Mark, OwnActivity},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// A change that arrives this soon after L1 Git let go of a hold that could
/// have made it counts as L1 Git's own.
pub(super) const OWN_TAIL: Duration = Duration::from_millis(250);

/// Roots prepared at once. The rest wait their turn, so a long list starts
/// a few Git commands at a time, and a slow root holds up only its own turn.
const PREPARING: usize = 4;

/// The watch thread's state: the watched worktrees, their bursts, and the
/// operating system watches that cover them.
pub(super) struct Engine {
    coordinator: Arc<Coordinator>,
    sink: Box<dyn Fn(RepositoryChange) + Send>,
    os: Option<Box<dyn Os>>,
    stopping: Arc<AtomicBool>,
    /// Where a root's preparation reports back, off this thread.
    messages: Sender<Message>,
    /// The roots of the last set, watched or not yet.
    wanted: BTreeSet<String>,
    /// Roots whose preparation is running or waiting its turn.
    pending: BTreeSet<String>,
    /// Pending roots that wait for a turn, in order.
    queued: VecDeque<String>,
    roots: BTreeMap<String, Watched>,
    watching: BTreeMap<PathBuf, Watching>,
    logged: HashSet<String>,
    #[cfg(target_os = "linux")]
    folder_budget: usize,
}

struct Watched {
    layout: Layout,
    burst: Burst,
    watches: Vec<(PathBuf, Watching)>,
    /// Linux only: whether the working tree's folders are watched one by one.
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "Linux walks folders")
    )]
    folders: bool,
    #[cfg(target_os = "linux")]
    walk: linux::Walk,
}

/// What a root needs before it is watched, found on its own thread: where
/// Git keeps its dirs, and on Linux the working tree folders to watch, or
/// `None` when there are more than the whole folder budget, the folders Git
/// ignores as a whole, and the excludes file.
pub(super) struct Prepared {
    layout: Layout,
    #[cfg(target_os = "linux")]
    folders: Option<Vec<PathBuf>>,
    #[cfg(target_os = "linux")]
    ignored: HashSet<PathBuf>,
    #[cfg(target_os = "linux")]
    excludes: Option<PathBuf>,
}

impl Engine {
    pub(super) fn new(
        coordinator: Arc<Coordinator>,
        sink: Box<dyn Fn(RepositoryChange) + Send>,
        os: Option<Box<dyn Os>>,
        stopping: Arc<AtomicBool>,
        messages: Sender<Message>,
    ) -> Self {
        Self {
            coordinator,
            sink,
            os,
            stopping,
            messages,
            wanted: BTreeSet::new(),
            pending: BTreeSet::new(),
            queued: VecDeque::new(),
            roots: BTreeMap::new(),
            watching: BTreeMap::new(),
            logged: HashSet::new(),
            #[cfg(target_os = "linux")]
            folder_budget: linux::folder_budget(),
        }
    }

    pub(super) fn run(mut self, receiver: &Receiver<Message>) {
        loop {
            let message = match self.next() {
                Some(next) => receiver.recv_timeout(next.saturating_duration_since(Instant::now())),
                None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(message) => {
                    if !self.handle(message) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.stopped() {
                return;
            }
            self.fire(Instant::now());
        }
    }

    /// Handles one message, and answers false for one that ends the watch.
    pub(super) fn handle(&mut self, message: Message) -> bool {
        match message {
            Message::Set(roots) => self.set(roots),
            Message::Seen(seen) => self.seen(seen),
            Message::Prepared(root, prepared) => self.prepared(root, prepared),
            #[cfg(target_os = "linux")]
            Message::Walked(root, walked) => self.walked(root, walked),
            Message::Stop => return false,
        }
        true
    }

    fn stopped(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    fn next(&self) -> Option<Instant> {
        self.roots
            .values()
            .filter_map(|watched| watched.burst.next())
            .min()
    }

    /// Replaces the watched set. A root that left it loses its watches at
    /// once. A new root is prepared on its own thread, so a slow or
    /// unreachable one holds back no other root's changes.
    pub(super) fn set(&mut self, roots: Vec<String>) {
        self.wanted = roots.into_iter().collect();
        let wanted = &self.wanted;
        self.roots.retain(|root, _| wanted.contains(root));
        if self.os.is_some() {
            let new: Vec<String> = self
                .wanted
                .iter()
                .filter(|root| !self.roots.contains_key(*root) && !self.pending.contains(*root))
                .cloned()
                .collect();
            for root in new {
                self.pending.insert(root.clone());
                self.queued.push_back(root);
            }
            self.start_preparing();
        }
        self.apply();
    }

    /// Starts preparing queued roots that are still wanted, while fewer than
    /// `PREPARING` run.
    fn start_preparing(&mut self) {
        while self.pending.len() - self.queued.len() < PREPARING {
            let Some(root) = self.queued.pop_front() else {
                return;
            };
            if self.wanted.contains(&root) {
                self.prepare(root.clone(), Message::Prepared)
                    .unwrap_or_else(|error| {
                        self.pending.remove(&root);
                        self.cannot_watch(&root, &error.to_string());
                    });
            } else {
                self.pending.remove(&root);
            }
        }
    }

    /// Prepares `root` on its own thread, within the folder budget the other
    /// roots leave, and sends what it found back as `done`.
    fn prepare(
        &self,
        root: String,
        done: fn(String, Result<Prepared, RepositoryError>) -> Message,
    ) -> std::io::Result<()> {
        let coordinator = Arc::clone(&self.coordinator);
        let stopping = Arc::clone(&self.stopping);
        let messages = self.messages.clone();
        #[cfg(target_os = "linux")]
        let budget = self
            .folder_budget
            .saturating_sub(self.folders_used(Some(&root)));
        #[cfg(not(target_os = "linux"))]
        let budget = 0;
        thread::Builder::new()
            .name("l1git-watch-prepare".into())
            .spawn(move || {
                let stop = move || stopping.load(Ordering::SeqCst);
                let prepared = prepare(&coordinator, &root, budget, &stop);
                let _ = messages.send(done(root, prepared));
            })
            .map(drop)
    }

    fn cannot_watch(&mut self, root: &str, error: &str) {
        self.log(
            root,
            &format!(
                "L1 Git cannot watch {root} for outside changes, so they appear when its window regains focus: {error}"
            ),
        );
    }

    /// Watches a root whose preparation finished, unless it left the set
    /// meanwhile. One that failed is tried again on the next set.
    pub(super) fn prepared(&mut self, root: String, prepared: Result<Prepared, RepositoryError>) {
        self.pending.remove(&root);
        self.start_preparing();
        if self.stopped() || !self.wanted.contains(&root) || self.roots.contains_key(&root) {
            return;
        }
        match prepared {
            Ok(prepared) => {
                let watched = self.watched(&root, prepared);
                self.roots.insert(root, watched);
                self.apply();
            }
            Err(error) => self.cannot_watch(&root, &error.message),
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn watched(&mut self, _root: &str, prepared: Prepared) -> Watched {
        let Prepared { layout } = prepared;
        let watches = [&layout.root, &layout.git_dir, &layout.common_dir]
            .into_iter()
            .map(|path| (path.clone(), Watching::Recursive))
            .collect();
        Watched {
            layout,
            burst: Burst::default(),
            watches,
            folders: false,
        }
    }

    /// Brings the operating system watches in line with the watched roots.
    fn apply(&mut self) {
        let wanted = plan(self.roots.values().flat_map(|watched| &watched.watches));
        let Some(os) = self.os.as_mut() else {
            return;
        };
        let mut changes: Vec<(PathBuf, Watching)> = self
            .watching
            .iter()
            .filter(|(path, watching)| wanted.get(*path) != Some(watching))
            .map(|(path, _)| (path.clone(), Watching::Not))
            .collect();
        for (path, _) in &changes {
            self.watching.remove(path);
        }
        let added: Vec<_> = wanted
            .into_iter()
            .filter(|(path, _)| !self.watching.contains_key(path))
            .collect();
        changes.extend(added.iter().cloned());
        if changes.is_empty() {
            return;
        }
        let failed: HashMap<PathBuf, String> = os.apply(changes).into_iter().collect();
        for (path, watching) in added {
            match failed.get(&path) {
                None => {
                    self.watching.insert(path, watching);
                }
                Some(error) => self.failed(&path, error),
            }
        }
    }

    /// Logs a failed watch once for each root that needed it.
    fn failed(&mut self, path: &Path, error: &str) {
        let roots: Vec<String> = self
            .roots
            .iter()
            .filter(|(_, watched)| {
                watched
                    .watches
                    .iter()
                    .any(|(watched, _)| path.starts_with(watched) || watched.starts_with(path))
            })
            .map(|(root, _)| root.clone())
            .collect();
        for root in roots {
            self.log(
                &root,
                &format!(
                    "L1 Git cannot watch {} for outside changes to {root}, so they appear when its window regains focus: {error}",
                    path.display()
                ),
            );
        }
    }

    fn log(&mut self, root: &str, message: &str) {
        if self.logged.insert(root.to_owned()) {
            eprintln!("{message}");
        }
    }

    pub(super) fn seen(&mut self, seen: Seen) {
        let Seen { at, paths, what } = seen;
        match what {
            What::Failed(error) => {
                let affected = self.affected(&paths);
                if affected.is_empty() {
                    self.log(
                        "",
                        &format!(
                            "L1 Git may miss outside changes until its window regains focus: {error}"
                        ),
                    );
                }
                for root in affected {
                    self.log(
                        &root,
                        &format!(
                            "L1 Git may miss outside changes to {root} until its window regains focus: {error}"
                        ),
                    );
                }
            }
            What::Lost => {
                for root in self.affected(&paths) {
                    if let Some(watched) = self.roots.get_mut(&root) {
                        watched.burst.note_all(at);
                        // A lost event may have been a folder that appeared.
                        #[cfg(target_os = "linux")]
                        {
                            watched.walk.due |= watched.folders;
                        }
                    }
                }
            }
            What::Changed { created, removed } => {
                let mut activity = HashMap::new();
                for path in &paths {
                    for watched in self.roots.values_mut() {
                        // Whether L1 Git made the change or not, the folders
                        // to watch may have changed with it.
                        #[cfg(target_os = "linux")]
                        if watched.folders && linux::changes_ignored(watched, path) {
                            watched.burst.touch(at);
                            watched.walk.due = true;
                        }
                        if !watched.layout.covers(path) {
                            continue;
                        }
                        let touched = classify(&watched.layout, path);
                        if touched == Touched::Ignored {
                            continue;
                        }
                        let common_dir = &watched.layout.common_dir;
                        let activity = activity
                            .entry(common_dir.clone())
                            .or_insert_with(|| self.coordinator.own_activity(common_dir));
                        if !own(activity, &watched.layout, path, &touched, at) {
                            watched.burst.note(at, touched);
                        }
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    if removed {
                        for path in &paths {
                            self.forget(path);
                        }
                    }
                    if created {
                        for path in &paths {
                            self.follow(path);
                        }
                    }
                }
                #[cfg(not(target_os = "linux"))]
                let _ = (created, removed);
            }
        }
    }

    /// The roots that `paths` belong to, or every root when there are none.
    fn affected(&self, paths: &[PathBuf]) -> Vec<String> {
        self.roots
            .iter()
            .filter(|(_, watched)| {
                paths.is_empty() || paths.iter().any(|path| watched.layout.covers(path))
            })
            .map(|(root, _)| root.clone())
            .collect()
    }

    /// Hands every burst that has ended to the sink. On Linux a burst that
    /// may have changed what Git ignores also walks its root's folders again,
    /// once.
    pub(super) fn fire(&mut self, now: Instant) {
        let ended: Vec<(String, Batch)> = self
            .roots
            .iter_mut()
            .filter_map(|(root, watched)| {
                let batch = watched
                    .burst
                    .poll(now, |lock| lock.symlink_metadata().is_ok())?;
                Some((root.clone(), batch))
            })
            .collect();
        #[cfg(target_os = "linux")]
        for (root, _) in &ended {
            if self
                .roots
                .get_mut(root)
                .is_some_and(|watched| std::mem::take(&mut watched.walk.due))
            {
                self.walk(root);
            }
        }
        for (root, batch) in ended {
            let Some(watched) = self.roots.get(&root) else {
                continue;
            };
            let Batch {
                mut areas,
                files,
                unchecked,
            } = batch;
            let stopping = Arc::clone(&self.stopping);
            let stop = move || stopping.load(Ordering::SeqCst);
            if unchecked
                || (!files.is_empty()
                    && layout::files_changed(&self.coordinator, &watched.layout, &files, &stop))
            {
                areas.insert(Area::Files);
            }
            if !areas.is_empty() && !self.stopped() {
                (self.sink)(RepositoryChange {
                    root,
                    areas: areas.into_iter().collect(),
                });
            }
        }
    }
}

/// Whether L1 Git itself could have made `touched`, seen at `path` at `at`:
/// `at` falls inside one of its write holds, inside an index refresh of this
/// worktree for its index, or inside a fetch or push for a remote-tracking
/// ref or tag. Reads that only wait for a lock are not counted. The write
/// loop rereads after each of L1 Git's own writes.
fn own(
    activity: &OwnActivity,
    layout: &Layout,
    path: &Path,
    touched: &Touched,
    at: Instant,
) -> bool {
    let held = |mark: &Mark| mark.covers(at, OWN_TAIL);
    let refreshed = || activity.refresh.get(&layout.git_dir).is_some_and(held);
    let fetching = || held(&activity.gate) && fetched(layout, path);
    held(&activity.write)
        || match touched {
            Touched::Area(Area::Index) => refreshed(),
            Touched::Area(Area::Refs) => fetching(),
            Touched::Lock(lock) => {
                fetching() || (*lock == layout.git_dir.join("index.lock") && refreshed())
            }
            Touched::Area(_) | Touched::File(_) | Touched::Ignored => false,
        }
}

/// Finds what `root` needs before it is watched.
fn prepare(
    coordinator: &Coordinator,
    root: &str,
    budget: usize,
    stop: &dyn Fn() -> bool,
) -> Result<Prepared, RepositoryError> {
    let layout = layout::resolve(coordinator, root, stop)?;
    #[cfg(target_os = "linux")]
    {
        let ignored = layout::ignored_folders(coordinator, &layout.root, stop);
        let folders = layout::folders(&layout.root, &ignored, budget);
        let excludes = layout::excludes_file(coordinator, &layout.root, stop);
        Ok(Prepared {
            layout,
            folders,
            ignored,
            excludes,
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = budget;
        Ok(Prepared { layout })
    }
}

/// Every wanted watch, without one that a recursive watch above it covers.
fn plan<'a>(
    watches: impl IntoIterator<Item = &'a (PathBuf, Watching)>,
) -> BTreeMap<PathBuf, Watching> {
    let mut wanted: BTreeMap<PathBuf, Watching> = BTreeMap::new();
    for (path, watching) in watches {
        let entry = wanted.entry(path.clone()).or_insert(*watching);
        if *watching == Watching::Recursive {
            *entry = Watching::Recursive;
        }
    }
    let recursive: Vec<PathBuf> = wanted
        .iter()
        .filter(|(_, watching)| **watching == Watching::Recursive)
        .map(|(path, _)| path.clone())
        .collect();
    wanted.retain(|path, _| {
        !recursive
            .iter()
            .any(|above| above != path && path.starts_with(above))
    });
    wanted
}

/// inotify has no recursive watch, and notify's emulation would place one on
/// every folder of a large working tree, `.git/objects` and ignored build
/// output included. So each working tree folder that Git does not ignore
/// gets its own watch, within a share of the user's inotify limit, and the
/// Git dirs get a few.
#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    /// The share of `fs.inotify.max_user_watches` that working tree folders
    /// may take, so editors and other watchers keep the rest.
    const SHARE: usize = 4;
    const DEFAULT_LIMIT: usize = 8192;

    pub(super) fn folder_budget() -> usize {
        std::fs::read_to_string("/proc/sys/fs/inotify/max_user_watches")
            .ok()
            .and_then(|limit| limit.trim().parse().ok())
            .unwrap_or(DEFAULT_LIMIT)
            / SHARE
    }

    /// A root's walk of its folders again, after a change to what Git
    /// ignores.
    #[derive(Debug, Default)]
    pub(super) struct Walk {
        /// The file Git reads ignore rules from besides the repository's.
        pub(super) excludes: Option<PathBuf>,
        /// The burst saw such a change, so its end walks the folders again.
        pub(super) due: bool,
        running: bool,
        /// Another burst that needs a walk ended while one ran.
        again: bool,
    }

    /// The watches a worktree keeps for as long as it is watched, even when
    /// their folder goes: its Git dirs and the refs below them.
    fn kept(layout: &Layout, path: &Path) -> bool {
        *path == layout.git_dir
            || *path == layout.common_dir
            || *path == layout.common_dir.join("refs")
    }

    /// Git folders watched while they exist, and again once they appear: the
    /// list of linked worktrees, `info/` with its exclude rules, and the
    /// reftable stacks, the shared one and a linked worktree's own, which
    /// holds its HEAD.
    fn git_folders(layout: &Layout) -> Vec<PathBuf> {
        let mut folders = vec![
            layout.common_dir.join("worktrees"),
            layout.common_dir.join("info"),
            layout.common_dir.join("reftable"),
        ];
        if !layout.is_main() {
            folders.push(layout.git_dir.join("reftable"));
        }
        folders
    }

    /// The watches for a worktree's Git metadata and the excludes file.
    fn git_watches(layout: &Layout, excludes: Option<&Path>) -> Vec<(PathBuf, Watching)> {
        let mut watches = vec![
            (layout.git_dir.clone(), Watching::Folder),
            (layout.common_dir.clone(), Watching::Folder),
            (layout.common_dir.join("refs"), Watching::Recursive),
        ];
        watches.extend(
            git_folders(layout)
                .into_iter()
                .filter(|folder| folder.is_dir())
                .map(|folder| (folder, Watching::Folder)),
        );
        if let Some(folder) = excludes
            .and_then(Path::parent)
            .filter(|folder| folder.is_dir())
        {
            watches.push((folder.to_owned(), Watching::Folder));
        }
        watches
    }

    /// Whether a change at `path` may change which folders Git ignores as a
    /// whole: an ignore file, or HEAD moving onto other tracked files. A
    /// checkout writes `HEAD`; a reset, merge, or rebase writes `ORIG_HEAD`;
    /// in a reftable repository both live in the git dir's stack.
    pub(super) fn changes_ignored(watched: &Watched, path: &Path) -> bool {
        let layout = &watched.layout;
        let info = layout.common_dir.join("info");
        (path.file_name().is_some_and(|name| name == ".gitignore")
            && matches!(classify(layout, path), Touched::File(_)))
            || *path == info
            || *path == info.join("exclude")
            || watched.walk.excludes.as_deref() == Some(path)
            || *path == layout.git_dir.join("HEAD")
            || *path == layout.git_dir.join("ORIG_HEAD")
            || path.starts_with(layout.git_dir.join("reftable"))
    }

    impl Engine {
        /// The watches that the roots watching folders one by one take,
        /// without `except`.
        pub(super) fn folders_used(&self, except: Option<&str>) -> usize {
            self.roots
                .iter()
                .filter(|(root, watched)| watched.folders && Some(root.as_str()) != except)
                .map(|(_, watched)| watched.watches.len())
                .sum()
        }

        pub(super) fn watched(&mut self, root: &str, prepared: Prepared) -> Watched {
            let Prepared {
                layout,
                folders,
                excludes,
                ..
            } = prepared;
            let mut watched = Watched {
                layout,
                burst: Burst::default(),
                watches: Vec::new(),
                folders: false,
                walk: Walk {
                    excludes,
                    ..Walk::default()
                },
            };
            self.rewatch(root, &mut watched, folders);
            watched
        }

        /// Sets the watches of `watched`, which is not in `roots`: its Git
        /// metadata, and its working tree folders unless there are more than
        /// the other roots leave room for.
        fn rewatch(&mut self, root: &str, watched: &mut Watched, folders: Option<Vec<PathBuf>>) {
            let budget = self
                .folder_budget
                .saturating_sub(self.folders_used(Some(root)));
            watched.watches = git_watches(&watched.layout, watched.walk.excludes.as_deref());
            match folders.filter(|folders| folders.len() <= budget) {
                Some(folders) => {
                    watched
                        .watches
                        .extend(folders.into_iter().map(|folder| (folder, Watching::Folder)));
                    watched.folders = true;
                }
                None => {
                    self.log(
                        root,
                        &format!(
                            "L1 Git watches only the Git metadata of {root}: its working tree has more folders than the inotify watch limit leaves room for, so file edits appear when its window regains focus."
                        ),
                    );
                    watched.folders = false;
                }
            }
        }

        /// Walks the folders of `root` again on their own thread, or once
        /// more after the walk that is running ends.
        pub(super) fn walk(&mut self, root: &str) {
            let Some(watched) = self.roots.get_mut(root) else {
                return;
            };
            if watched.walk.running {
                watched.walk.again = true;
                return;
            }
            watched.walk.running = true;
            if let Err(error) = self.prepare(root.to_owned(), Message::Walked) {
                if let Some(watched) = self.roots.get_mut(root) {
                    watched.walk.running = false;
                }
                self.cannot_watch(root, &error.to_string());
            }
        }

        /// Watches the folders a walk found and stops watching those it found
        /// Git ignores. A folder that appeared while the walk ran, and that
        /// `follow` watched, stays watched.
        pub(super) fn walked(&mut self, root: String, walked: Result<Prepared, RepositoryError>) {
            let Some(mut watched) = self.roots.remove(&root) else {
                return;
            };
            watched.walk.running = false;
            let again = std::mem::take(&mut watched.walk.again);
            match walked {
                Ok(_) if self.stopped() => {}
                Ok(Prepared {
                    layout,
                    folders,
                    ignored,
                    excludes,
                }) => {
                    let now_ignored =
                        |folder: &Path| folder.ancestors().any(|above| ignored.contains(above));
                    let folders = folders.map(|found| {
                        let mut all: BTreeSet<PathBuf> = watched
                            .watches
                            .iter()
                            .map(|(folder, _)| folder)
                            .filter(|folder| {
                                folder.starts_with(&layout.root)
                                    && !folder.starts_with(&layout.git_dir)
                                    && !folder.starts_with(&layout.common_dir)
                                    && !now_ignored(folder)
                            })
                            .cloned()
                            .collect();
                        all.extend(found);
                        all.into_iter().collect()
                    });
                    watched.layout = layout;
                    watched.walk.excludes = excludes;
                    self.rewatch(&root, &mut watched, folders);
                }
                Err(error) => self.cannot_watch(&root, &error.message),
            }
            self.roots.insert(root.clone(), watched);
            if again {
                self.walk(&root);
            }
            self.apply();
        }

        /// Forgets the watches at and below a folder that went. inotify drops
        /// a watch whose folder is removed or moved away, so one that comes
        /// back, `.git/worktrees` included, must be watched again.
        pub(super) fn forget(&mut self, path: &Path) {
            self.watching
                .retain(|watched, _| !watched.starts_with(path));
            for watched in self.roots.values_mut() {
                let layout = &watched.layout;
                watched
                    .watches
                    .retain(|(folder, _)| !folder.starts_with(path) || kept(layout, folder));
            }
        }

        /// Watches a folder that appeared in a working tree whose folders
        /// are watched one by one, unless Git ignores it, and watches again a
        /// kept one that came back.
        pub(super) fn follow(&mut self, path: &Path) {
            if !path.is_dir() {
                return;
            }
            let budget = self.folder_budget.saturating_sub(self.folders_used(None));
            let stopping = Arc::clone(&self.stopping);
            let stop = move || stopping.load(Ordering::SeqCst);
            let mut grew = false;
            for watched in self.roots.values_mut() {
                if watched.watches.iter().any(|(folder, _)| folder == path) {
                    grew |= !self.watching.contains_key(path);
                    continue;
                }
                // The first linked worktree creates the folder that lists
                // them, and `git refs migrate` the reftable stack.
                if git_folders(&watched.layout)
                    .iter()
                    .any(|folder| folder == path)
                {
                    watched.watches.push((path.to_owned(), Watching::Folder));
                    grew = true;
                    continue;
                }
                if !watched.folders || !matches!(classify(&watched.layout, path), Touched::File(_))
                {
                    continue;
                }
                let files = BTreeSet::from([path.to_owned()]);
                if !layout::files_changed(&self.coordinator, &watched.layout, &files, &stop) {
                    continue;
                }
                let ignored = layout::ignored_folders(&self.coordinator, path, &stop);
                if let Some(folders) = layout::folders(path, &ignored, budget) {
                    watched
                        .watches
                        .extend(folders.into_iter().map(|folder| (folder, Watching::Folder)));
                    grew = true;
                }
            }
            if grew {
                self.apply();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::burst::LOCK_POLL;
    use super::*;
    use crate::Limits;
    use std::{
        fs,
        process::Command,
        sync::{Mutex, mpsc},
    };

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

    type Applied = Arc<Mutex<Vec<Vec<(PathBuf, Watching)>>>>;

    struct Fake(Applied);

    impl Os for Fake {
        fn apply(&mut self, changes: Vec<(PathBuf, Watching)>) -> Vec<(PathBuf, String)> {
            self.0.lock().unwrap().push(changes);
            Vec::new()
        }
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        main: PathBuf,
        linked: PathBuf,
        other: PathBuf,
        coordinator: Arc<Coordinator>,
        applied: Applied,
        changes: mpsc::Receiver<RepositoryChange>,
        messages: mpsc::Receiver<Message>,
        engine: Engine,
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
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(root, &["add", "a.txt"]);
        git(root, &["commit", "--quiet", "-m", "Initial"]);
    }

    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let main = base.join("main");
        repository(&main);
        let linked = base.join("linked");
        git(
            &main,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "topic",
                linked.to_str().unwrap(),
            ],
        );
        let other = base.join("other");
        repository(&other);
        let coordinator = Arc::new(Coordinator::new(Limits::default(), base.join("undo")));
        let applied = Applied::default();
        let (sender, changes) = mpsc::channel();
        let (prepared, messages) = mpsc::channel();
        let engine = Engine::new(
            Arc::clone(&coordinator),
            Box::new(move |change| sender.send(change).unwrap()),
            Some(Box::new(Fake(Arc::clone(&applied)))),
            Arc::default(),
            prepared,
        );
        Fixture {
            _temp: temp,
            main,
            linked,
            other,
            coordinator,
            applied,
            changes,
            messages,
            engine,
        }
    }

    fn text(path: &Path) -> String {
        path.to_str().unwrap().to_owned()
    }

    fn changed(at: Instant, paths: &[PathBuf]) -> Seen {
        Seen {
            at,
            paths: paths.to_vec(),
            what: What::Changed {
                created: false,
                removed: false,
            },
        }
    }

    impl Fixture {
        /// Sets the roots and waits until each is prepared.
        fn set(&mut self, roots: Vec<String>) {
            self.engine.set(roots);
            self.prepare();
        }

        fn prepare(&mut self) {
            while !self.engine.pending.is_empty() {
                let message = self.messages.recv().unwrap();
                assert!(matches!(message, Message::Prepared(..)));
                self.engine.handle(message);
            }
        }

        fn watched_now(&self) -> BTreeMap<PathBuf, Watching> {
            self.engine.watching.clone()
        }

        fn calls(&self) -> usize {
            self.applied.lock().unwrap().len()
        }

        /// Handles every message that arrives until none has for a while,
        /// and answers how many there were.
        #[cfg(target_os = "linux")]
        fn settle(&mut self) -> usize {
            let mut handled = 0;
            while let Ok(message) = self.messages.recv_timeout(Duration::from_secs(2)) {
                self.engine.handle(message);
                handled += 1;
            }
            handled
        }

        /// Ends every burst and answers what reached the sink.
        fn fired(&mut self, after: Instant) -> Vec<RepositoryChange> {
            self.engine.fire(after + Duration::from_secs(1));
            self.changes.try_iter().collect()
        }
    }

    fn change(root: &Path, areas: &[Area]) -> RepositoryChange {
        RepositoryChange {
            root: text(root),
            areas: areas.to_vec(),
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_set_watches_each_worktree_and_its_git_dirs_once() {
        let mut fixture = fixture();
        let (main, linked) = (fixture.main.clone(), fixture.linked.clone());
        fixture.set(vec![text(&main), text(&linked)]);
        assert_eq!(
            fixture.watched_now(),
            BTreeMap::from([
                (linked.clone(), Watching::Recursive),
                (main.clone(), Watching::Recursive),
            ]),
            "the main worktree's watch covers the shared git dir"
        );
        fixture.set(vec![text(&linked)]);
        assert_eq!(
            fixture.watched_now(),
            BTreeMap::from([
                (linked.clone(), Watching::Recursive),
                (main.join(".git"), Watching::Recursive),
            ])
        );
        let applied = fixture.applied.lock().unwrap().last().unwrap().clone();
        assert!(applied.contains(&(main.clone(), Watching::Not)));
        assert!(applied.contains(&(main.join(".git"), Watching::Recursive)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_watches_each_folder_the_git_dirs_and_new_folders() {
        let mut fixture = fixture();
        let other = fixture.other.clone();
        fs::create_dir_all(other.join("src/deep")).unwrap();
        fs::create_dir_all(other.join("target/debug")).unwrap();
        fs::write(other.join("target/debug/x.o"), "").unwrap();
        fs::write(other.join(".gitignore"), "target/\n").unwrap();
        fixture.set(vec![text(&other)]);
        let watching = fixture.watched_now();
        for folder in ["", "src", "src/deep", ".git"] {
            assert_eq!(
                watching.get(&other.join(folder)),
                Some(&Watching::Folder),
                "{folder}: {watching:?}"
            );
        }
        assert_eq!(
            watching.get(&other.join(".git/refs")),
            Some(&Watching::Recursive)
        );
        assert!(!watching.contains_key(&other.join("target")));
        assert!(!watching.contains_key(&other.join(".git/objects")));
        fs::create_dir_all(other.join("new/inner")).unwrap();
        fs::create_dir_all(other.join(".git/worktrees")).unwrap();
        fixture.engine.seen(Seen {
            at: Instant::now(),
            paths: vec![other.join("new"), other.join(".git/worktrees")],
            what: What::Changed {
                created: true,
                removed: false,
            },
        });
        let watching = fixture.watched_now();
        for folder in ["new", "new/inner", ".git/worktrees"] {
            assert_eq!(
                watching.get(&other.join(folder)),
                Some(&Watching::Folder),
                "{folder}: {watching:?}"
            );
        }
    }

    /// A repository that keeps its refs in reftable, or `false` when this
    /// Git cannot make one (before 2.45).
    #[cfg(target_os = "linux")]
    fn reftable_repository(root: &Path) -> bool {
        fs::create_dir_all(root).unwrap();
        let made = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["init", "--quiet", "--ref-format=reftable"])
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        if !made.status.success() {
            eprintln!("skipped: this Git has no reftable");
            return false;
        }
        for (key, value) in [("user.name", "Ada"), ("user.email", "ada@example.test")] {
            git(root, &["config", key, value]);
        }
        fs::write(root.join("a.txt"), "a\n").unwrap();
        git(root, &["add", "a.txt"]);
        git(root, &["commit", "--quiet", "-m", "Initial"]);
        true
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_watches_the_reftable_stacks_of_a_repository_and_its_linked_worktree() {
        let mut fixture = fixture();
        let base = fixture.main.parent().unwrap().to_owned();
        let main = base.join("table");
        if !reftable_repository(&main) {
            return;
        }
        let linked = base.join("table-linked");
        git(
            &main,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "side",
                linked.to_str().unwrap(),
            ],
        );
        fixture.set(vec![text(&main), text(&linked)]);
        let watching = fixture.watched_now();
        for folder in [".git/reftable", ".git/worktrees/table-linked/reftable"] {
            assert_eq!(
                watching.get(&main.join(folder)),
                Some(&Watching::Folder),
                "{folder}: {watching:?}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_walks_the_folders_again_once_after_an_ignore_rule_changes() {
        let mut fixture = fixture();
        let other = fixture.other.clone();
        for folder in ["build/out", "cache", "docs"] {
            fs::create_dir_all(other.join(folder)).unwrap();
            fs::write(other.join(folder).join("x.txt"), "x\n").unwrap();
        }
        fs::write(other.join(".gitignore"), "build/\n").unwrap();
        fs::write(other.join(".git/info/exclude"), "cache/\n").unwrap();
        fixture.set(vec![text(&other)]);
        let watched = |fixture: &Fixture, folder: &str| {
            fixture.watched_now().get(&other.join(folder)) == Some(&Watching::Folder)
        };
        assert!(!watched(&fixture, "build") && !watched(&fixture, "cache"));
        assert!(watched(&fixture, "docs"));

        // An edit that stops ignoring build/ and starts ignoring docs/.
        fs::write(other.join(".gitignore"), "docs/\n").unwrap();
        let at = Instant::now();
        fixture
            .engine
            .seen(changed(at, &[other.join(".gitignore")]));
        fixture.engine.seen(changed(
            at + Duration::from_millis(10),
            &[other.join(".gitignore")],
        ));
        assert_eq!(fixture.fired(at), [change(&other, &[Area::Files])]);
        assert_eq!(fixture.settle(), 1, "one walk for one burst");
        for folder in ["build", "build/out"] {
            assert!(watched(&fixture, folder), "{folder}");
        }
        assert!(!watched(&fixture, "docs"), "a folder Git now ignores");

        // info/exclude changes no file Git reports, so nothing rereads.
        fs::write(other.join(".git/info/exclude"), "").unwrap();
        let at = Instant::now();
        fixture
            .engine
            .seen(changed(at, &[other.join(".git/info/exclude")]));
        assert_eq!(fixture.fired(at), []);
        assert_eq!(fixture.settle(), 1);
        assert!(watched(&fixture, "cache"));
    }

    #[test]
    fn a_long_set_is_prepared_a_few_roots_at_a_time() {
        let mut fixture = fixture();
        let base = fixture.main.parent().unwrap().to_owned();
        let roots: Vec<PathBuf> = (0..PREPARING + 2)
            .map(|index| {
                let root = base.join(format!("many{index}"));
                repository(&root);
                root
            })
            .collect();
        fixture
            .engine
            .set(roots.iter().map(|root| text(root)).collect());
        assert_eq!(fixture.engine.pending.len(), roots.len());
        assert_eq!(fixture.engine.queued.len(), 2);
        fixture.prepare();
        assert_eq!(fixture.engine.roots.len(), roots.len());
        assert!(fixture.engine.queued.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_watches_a_folder_again_once_it_comes_back() {
        let mut fixture = fixture();
        let other = fixture.other.clone();
        fs::create_dir_all(other.join("docs/deep")).unwrap();
        fs::create_dir_all(other.join(".git/worktrees")).unwrap();
        fixture.set(vec![text(&other)]);
        let gone = |paths: &[PathBuf]| Seen {
            at: Instant::now(),
            paths: paths.to_vec(),
            what: What::Changed {
                created: false,
                removed: true,
            },
        };
        let came = |paths: &[PathBuf]| Seen {
            at: Instant::now(),
            paths: paths.to_vec(),
            what: What::Changed {
                created: true,
                removed: false,
            },
        };
        for folder in ["docs", "docs/deep", ".git/worktrees"] {
            assert!(
                fixture.watched_now().contains_key(&other.join(folder)),
                "{folder}"
            );
        }
        fs::remove_dir_all(other.join("docs")).unwrap();
        fs::remove_dir(other.join(".git/worktrees")).unwrap();
        fixture
            .engine
            .seen(gone(&[other.join("docs"), other.join(".git/worktrees")]));
        let watching = fixture.watched_now();
        for folder in ["docs", "docs/deep", ".git/worktrees"] {
            assert!(!watching.contains_key(&other.join(folder)), "{folder}");
        }
        assert_eq!(watching.get(&other.join(".git")), Some(&Watching::Folder));
        let calls = fixture.calls();
        fs::create_dir_all(other.join("docs/new")).unwrap();
        fs::create_dir(other.join(".git/worktrees")).unwrap();
        fixture
            .engine
            .seen(came(&[other.join("docs"), other.join(".git/worktrees")]));
        let watching = fixture.watched_now();
        for folder in ["docs", "docs/new", ".git/worktrees"] {
            assert_eq!(
                watching.get(&other.join(folder)),
                Some(&Watching::Folder),
                "{folder}: {watching:?}"
            );
        }
        let applied: Vec<_> = fixture.applied.lock().unwrap()[calls..]
            .iter()
            .flatten()
            .cloned()
            .collect();
        assert!(applied.contains(&(other.join("docs"), Watching::Folder)));
        assert!(applied.contains(&(other.join(".git/worktrees"), Watching::Folder)));
    }

    #[test]
    fn the_same_set_again_changes_nothing_and_a_new_set_replaces_it() {
        let mut fixture = fixture();
        let (main, other) = (fixture.main.clone(), fixture.other.clone());
        fixture.set(vec![text(&main), text(&other)]);
        let first = fixture.watched_now();
        let calls = fixture.calls();
        fixture.set(vec![text(&other), text(&main), text(&main)]);
        assert_eq!(fixture.watched_now(), first);
        assert_eq!(
            fixture.applied.lock().unwrap()[calls..]
                .iter()
                .flatten()
                .count(),
            0
        );
        fixture.set(vec![text(&other)]);
        assert!(
            fixture
                .watched_now()
                .keys()
                .all(|path| path.starts_with(&other)),
            "{:?}",
            fixture.watched_now()
        );
        assert_eq!(fixture.engine.roots.len(), 1);
        fixture.set(vec![]);
        assert!(fixture.watched_now().is_empty());
        assert!(fixture.engine.roots.is_empty());
    }

    #[test]
    fn a_root_that_is_not_a_worktree_is_skipped_and_retried() {
        let mut fixture = fixture();
        let missing = fixture.main.parent().unwrap().join("later");
        let other = fixture.other.clone();
        fixture.set(vec![text(&missing), text(&other)]);
        assert_eq!(fixture.engine.roots.len(), 1);
        repository(&missing);
        fixture.set(vec![text(&missing), text(&other)]);
        assert_eq!(fixture.engine.roots.len(), 2);
    }

    #[test]
    fn a_burst_reaches_every_worktree_that_shares_the_path_once() {
        let mut fixture = fixture();
        let (main, linked, other) = (
            fixture.main.clone(),
            fixture.linked.clone(),
            fixture.other.clone(),
        );
        fixture.set(vec![text(&main), text(&linked), text(&other)]);
        let at = Instant::now();
        fs::write(main.join("a.txt"), "edited\n").unwrap();
        fixture.engine.seen(changed(
            at,
            &[
                main.join("a.txt"),
                main.join(".git/index.lock"),
                main.join(".git/index"),
                main.join(".git/refs/heads/topic"),
                main.join(".git/objects/ab/cdef"),
            ],
        ));
        fixture
            .engine
            .seen(changed(at, &[main.join(".git/worktrees/linked/HEAD")]));
        let mut fired = fixture.fired(at);
        fired.sort_by(|a, b| a.root.cmp(&b.root));
        assert_eq!(
            fired,
            [
                change(&linked, &[Area::Refs]),
                change(&main, &[Area::Files, Area::Index, Area::Refs]),
            ]
        );
        assert_eq!(fixture.fired(at), []);
    }

    #[test]
    fn ignored_and_nested_paths_alone_fire_nothing() {
        let mut fixture = fixture();
        let main = fixture.main.clone();
        fs::write(main.join(".gitignore"), "target/\n").unwrap();
        fs::create_dir_all(main.join("target/debug")).unwrap();
        fs::write(main.join("target/debug/x.o"), "").unwrap();
        repository(&main.join("vendor/lib"));
        fixture.set(vec![text(&main)]);
        let at = Instant::now();
        fixture.engine.seen(changed(
            at,
            &[
                main.join("target/debug/x.o"),
                main.join("vendor/lib/a.txt"),
                main.join("vendor/lib/.git/index"),
                main.join(".git/logs/HEAD"),
            ],
        ));
        assert_eq!(fixture.fired(at), []);
    }

    #[test]
    fn events_while_l1_git_writes_and_just_after_are_its_own() {
        let mut fixture = fixture();
        let (main, linked) = (fixture.main.clone(), fixture.linked.clone());
        fixture.set(vec![text(&main), text(&linked)]);
        let common_dir = main.join(".git");
        let paths = [
            main.join("a.txt"),
            main.join(".git/index"),
            linked.join("a.txt"),
            main.join(".git/rebase-merge"),
        ];
        let coordinator = Arc::clone(&fixture.coordinator);
        coordinator.writing(&common_dir, || {
            fixture.engine.seen(changed(Instant::now(), &paths));
        });
        let released = coordinator
            .own_activity(&common_dir)
            .write
            .released()
            .unwrap();
        fixture
            .engine
            .seen(changed(released + OWN_TAIL / 2, &paths));
        assert_eq!(fixture.fired(released), []);
        fixture.engine.seen(changed(released + OWN_TAIL, &paths));
        let mut fired = fixture.fired(released + OWN_TAIL);
        fired.sort_by(|a, b| a.root.cmp(&b.root));
        assert_eq!(
            fired,
            [
                change(&linked, &[Area::Files]),
                change(&main, &[Area::Files, Area::Index, Area::Operation]),
            ]
        );
    }

    #[test]
    fn a_fetch_or_index_refresh_hides_only_what_it_writes() {
        let mut fixture = fixture();
        let main = fixture.main.clone();
        fixture.set(vec![text(&main)]);
        let common_dir = main.join(".git");
        let paths = [
            main.join("a.txt"),
            main.join(".git/index"),
            main.join(".git/refs/remotes/origin/main"),
        ];
        let coordinator = Arc::clone(&fixture.coordinator);
        let at = Instant::now();
        coordinator.gated(&common_dir, || {
            fixture.engine.seen(changed(Instant::now(), &paths));
        });
        assert_eq!(
            fixture.fired(at),
            [change(&main, &[Area::Files, Area::Index])]
        );
        let (held, holding) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let refreshed = common_dir.clone();
        coordinator.refresh_later(move |writers| {
            writers.unless_busy(&refreshed, &refreshed, |_| {
                held.send(()).unwrap();
                released.recv().unwrap();
            });
        });
        holding.recv().unwrap();
        // Past the gate's tail, while the refresh still holds.
        let at = Instant::now() + OWN_TAIL;
        fixture.engine.seen(changed(at, &paths));
        release.send(()).unwrap();
        coordinator.wait_for_refreshes();
        assert_eq!(
            fixture.fired(at),
            [change(&main, &[Area::Files, Area::Refs])]
        );
    }

    #[test]
    fn a_read_under_the_write_lock_hides_no_outside_change() {
        let mut fixture = fixture();
        let main = fixture.main.clone();
        fixture.set(vec![text(&main)]);
        let common_dir = main.join(".git");
        let branch = [main.join(".git/refs/heads/made-outside")];
        let coordinator = Arc::clone(&fixture.coordinator);
        let at = Instant::now();
        coordinator.read_under_gate(&common_dir, || {
            coordinator.read_under_write_lock(&common_dir, || {
                fixture.engine.seen(changed(Instant::now(), &branch));
            });
        });
        assert_eq!(fixture.fired(at), [change(&main, &[Area::Refs])]);
        let root = text(&main);
        coordinator.undo_history(&root).unwrap();
        coordinator.merge_state(&root).unwrap();
        fixture.engine.seen(changed(Instant::now(), &branch));
        assert_eq!(
            fixture.fired(Instant::now()),
            [change(&main, &[Area::Refs])],
            "just after the reads an outside change rereads"
        );
        assert_eq!(
            coordinator.own_activity(&common_dir),
            OwnActivity::default()
        );
    }

    #[test]
    fn a_fetch_hides_only_remote_tracking_refs_and_tags() {
        let mut fixture = fixture();
        let main = fixture.main.clone();
        fixture.set(vec![text(&main)]);
        let common_dir = main.join(".git");
        let fetched = [
            main.join(".git/refs/remotes/origin/main"),
            main.join(".git/refs/remotes/origin/main.lock"),
            main.join(".git/refs/tags/v1"),
            main.join(".git/FETCH_HEAD"),
        ];
        // A checkout, a stash, and a branch made in a terminal.
        let outside = [
            main.join(".git/HEAD"),
            main.join(".git/refs/stash"),
            main.join(".git/logs/refs/stash"),
            main.join(".git/refs/heads/made-outside"),
        ];
        let coordinator = Arc::clone(&fixture.coordinator);
        let at = Instant::now();
        coordinator.gated(&common_dir, || {
            fixture.engine.seen(changed(Instant::now(), &fetched));
        });
        assert_eq!(fixture.fired(at), []);
        for path in outside {
            let at = Instant::now();
            coordinator.gated(&common_dir, || {
                fixture
                    .engine
                    .seen(changed(Instant::now(), std::slice::from_ref(&path)));
            });
            assert_eq!(
                fixture.fired(at),
                [change(&main, &[Area::Refs])],
                "{}",
                path.display()
            );
        }
    }

    #[test]
    fn an_event_from_before_a_hold_started_is_not_its_own() {
        let mut fixture = fixture();
        let main = fixture.main.clone();
        fixture.set(vec![text(&main)]);
        let common_dir = main.join(".git");
        let coordinator = Arc::clone(&fixture.coordinator);
        let before = Instant::now();
        std::thread::sleep(Duration::from_millis(5));
        let paths = [
            main.join(".git/refs/heads/made-outside"),
            main.join("a.txt"),
        ];
        coordinator.writing(&common_dir, || {
            // The event waited in the queue while L1 Git began to write.
            fixture.engine.seen(changed(before, &paths));
        });
        fixture.engine.seen(changed(before, &paths));
        assert_eq!(
            fixture.fired(before),
            [change(&main, &[Area::Files, Area::Refs])]
        );
    }

    #[test]
    fn an_index_refresh_hides_only_its_own_worktree_s_index() {
        let mut fixture = fixture();
        let (main, linked) = (fixture.main.clone(), fixture.linked.clone());
        fixture.set(vec![text(&main), text(&linked)]);
        let common_dir = main.join(".git");
        let linked_git_dir = common_dir.join("worktrees/linked");
        let (held, holding) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let (refreshed, git_dir) = (common_dir.clone(), linked_git_dir.clone());
        fixture.coordinator.refresh_later(move |writers| {
            writers.unless_busy(&refreshed, &git_dir, |_| {
                held.send(()).unwrap();
                released.recv().unwrap();
            });
        });
        holding.recv().unwrap();
        let at = Instant::now();
        fixture.engine.seen(changed(
            at,
            &[
                main.join(".git/index"),
                linked_git_dir.join("index"),
                linked_git_dir.join("index.lock"),
            ],
        ));
        release.send(()).unwrap();
        fixture.coordinator.wait_for_refreshes();
        assert_eq!(fixture.fired(at), [change(&main, &[Area::Index])]);
    }

    #[test]
    fn a_bare_repository_s_linked_worktrees_see_worktrees_come_and_go() {
        let mut fixture = fixture();
        let base = fixture.main.parent().unwrap().to_owned();
        let bare = base.join("bare.git");
        git(
            &base,
            &[
                "clone",
                "--quiet",
                "--bare",
                fixture.main.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        let one = base.join("one");
        git(
            &bare,
            &["worktree", "add", "--quiet", one.to_str().unwrap(), "main"],
        );
        fixture.set(vec![text(&one), text(&bare)]);
        assert_eq!(
            fixture.engine.roots.len(),
            1,
            "a bare repository has no worktree"
        );
        let at = Instant::now();
        fixture.engine.seen(changed(
            at,
            &[
                bare.join("worktrees/two"),
                bare.join("worktrees/two/gitdir"),
            ],
        ));
        assert_eq!(fixture.fired(at), [change(&one, &[Area::Worktrees])]);
    }

    #[test]
    fn an_ignored_burst_of_any_size_fires_nothing() {
        let mut fixture = fixture();
        let main = fixture.main.clone();
        fs::write(main.join(".gitignore"), "node_modules/\n").unwrap();
        let mut paths = vec![main.join("node_modules")];
        for package in 0..250 {
            let folder = main.join(format!("node_modules/p{package}"));
            fs::create_dir_all(&folder).unwrap();
            paths.push(folder.clone());
            for file in 0..100 {
                paths.push(folder.join(format!("f{file}.js")));
            }
        }
        fixture.set(vec![text(&main)]);
        let at = Instant::now();
        fixture.engine.seen(changed(at, &paths));
        assert_eq!(fixture.fired(at), []);
        fixture.engine.seen(changed(at, &[main.join("a.txt")]));
        assert_eq!(fixture.fired(at), [change(&main, &[Area::Files])]);
    }

    #[test]
    fn a_root_still_being_prepared_holds_back_no_other_root() {
        let mut fixture = fixture();
        let (main, other) = (fixture.main.clone(), fixture.other.clone());
        fixture.set(vec![text(&main)]);
        fixture.engine.set(vec![text(&main), text(&other)]);
        assert!(fixture.engine.pending.contains(&text(&other)));
        let at = Instant::now();
        fixture.engine.seen(changed(at, &[main.join(".git/index")]));
        assert_eq!(fixture.fired(at), [change(&main, &[Area::Index])]);
        // A root that leaves the set before it is prepared is not watched.
        fixture.engine.set(vec![text(&main)]);
        fixture.prepare();
        assert_eq!(fixture.engine.roots.len(), 1);
        fixture.set(vec![text(&main), text(&other)]);
        assert_eq!(fixture.engine.roots.len(), 2);
    }

    #[test]
    fn another_repository_s_write_hides_nothing_here() {
        let mut fixture = fixture();
        let (main, other) = (fixture.main.clone(), fixture.other.clone());
        fixture.set(vec![text(&main), text(&other)]);
        let coordinator = Arc::clone(&fixture.coordinator);
        let at = Instant::now();
        coordinator.writing(&other.join(".git"), || {
            fixture
                .engine
                .seen(changed(Instant::now(), &[main.join(".git/index")]));
        });
        assert_eq!(fixture.fired(at), [change(&main, &[Area::Index])]);
    }

    #[test]
    fn a_burst_waits_for_a_lock_file_to_go() {
        let mut fixture = fixture();
        let main = fixture.main.clone();
        fixture.set(vec![text(&main)]);
        let lock = main.join(".git/index.lock");
        fs::write(&lock, "").unwrap();
        let at = Instant::now();
        fixture
            .engine
            .seen(changed(at, &[lock.clone(), main.join(".git/index")]));
        assert_eq!(fixture.fired(at), []);
        fs::remove_file(&lock).unwrap();
        assert_eq!(
            fixture.fired(at + LOCK_POLL),
            [change(&main, &[Area::Index])]
        );
    }

    #[test]
    fn a_lost_event_rereads_everything_of_its_worktree() {
        let mut fixture = fixture();
        let (main, other) = (fixture.main.clone(), fixture.other.clone());
        fixture.set(vec![text(&main), text(&other)]);
        let at = Instant::now();
        fixture.engine.seen(Seen {
            at,
            paths: vec![main.join("src")],
            what: What::Lost,
        });
        fixture.engine.seen(Seen {
            at,
            paths: vec![other.join("x")],
            what: What::Failed("overflow".into()),
        });
        assert_eq!(
            fixture.fired(at),
            [change(
                &main,
                &[
                    Area::Files,
                    Area::Index,
                    Area::Operation,
                    Area::Refs,
                    Area::Worktrees
                ]
            )]
        );
    }

    #[test]
    fn a_plan_drops_watches_under_a_recursive_one() {
        let watches = [
            (PathBuf::from("/r"), Watching::Recursive),
            (PathBuf::from("/r/.git"), Watching::Recursive),
            (PathBuf::from("/r/.git/refs"), Watching::Folder),
            (PathBuf::from("/w"), Watching::Folder),
            (PathBuf::from("/w"), Watching::Recursive),
            (PathBuf::from("/w2"), Watching::Folder),
            (PathBuf::from("/w2/src"), Watching::Folder),
        ];
        assert_eq!(
            plan(&watches),
            BTreeMap::from([
                (PathBuf::from("/r"), Watching::Recursive),
                (PathBuf::from("/w"), Watching::Recursive),
                (PathBuf::from("/w2"), Watching::Folder),
                (PathBuf::from("/w2/src"), Watching::Folder),
            ])
        );
    }
}
