//! Notices changes made outside L1 Git, in a terminal or an editor, to the
//! worktrees the UI lists, and reports one change per burst and worktree. It
//! only reads: it never writes, takes no repository lock, and turns on no
//! file system monitor. A watch that fails is logged once and otherwise
//! ignored, because window focus still rereads everything.

mod burst;
mod classify;
mod engine;
mod layout;
mod os;

use crate::{Coordinator, RepositoryError};
use engine::{Engine, Prepared};
use os::{Native, Os, Seen};
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};

/// The whole set of worktree roots to watch. Each request replaces the last.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchRequest {
    pub roots: Vec<String>,
}

/// One burst of outside changes to one watched worktree. `root` is the string
/// the UI sent. `areas` is sorted, without duplicates, and never empty.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryChange {
    pub root: String,
    pub areas: Vec<Area>,
}

/// What a change touched, in the order a reread cares about it least to
/// most: working tree files, the index, a merge, rebase, cherry-pick, revert,
/// sequencer, or bisect in progress, refs (HEAD, branches, tags, stash,
/// remotes, config), and the list of linked worktrees.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum Area {
    Files,
    Index,
    Operation,
    Refs,
    Worktrees,
}

enum Message {
    Set(Vec<String>),
    Seen(Seen),
    /// A root's preparation finished on its own thread.
    Prepared(String, Result<Prepared, RepositoryError>),
    /// A watched root's folders were walked again on their own thread.
    #[cfg(target_os = "linux")]
    Walked(String, Result<Prepared, RepositoryError>),
    Stop,
}

/// Watches a set of worktrees on its own thread and hands each burst of
/// outside changes to a sink on that thread. Keep one per process.
pub struct Watch {
    sender: Sender<Message>,
    stopping: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Watch {
    pub fn new(
        coordinator: Arc<Coordinator>,
        sink: impl Fn(RepositoryChange) + Send + 'static,
    ) -> Self {
        Self::start(coordinator, Box::new(sink), Native::start)
    }

    fn start(
        coordinator: Arc<Coordinator>,
        sink: Box<dyn Fn(RepositoryChange) + Send>,
        os: impl FnOnce(Sender<Message>) -> Result<Box<dyn Os>, String> + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let events = sender.clone();
        let messages = sender.clone();
        let stop = Arc::clone(&stopping);
        let thread = thread::Builder::new()
            .name("l1git-watch".into())
            .spawn(move || {
                let os = os(events)
                    .map_err(|error| {
                        eprintln!(
                            "L1 Git cannot watch repositories for outside changes, so they appear when its window regains focus: {error}"
                        );
                    })
                    .ok();
                Engine::new(coordinator, sink, os, stop, messages).run(&receiver);
            })
            .map_err(|error| {
                eprintln!(
                    "L1 Git cannot watch repositories for outside changes, so they appear when its window regains focus: {error}"
                );
            })
            .ok();
        Self {
            sender,
            stopping,
            thread: Mutex::new(thread),
        }
    }

    /// Replaces the watched set with `roots` and returns at once. A thread
    /// for each new root asks Git where it keeps its Git dirs, so a slow root
    /// holds back no other. A root that is already watched keeps its watch,
    /// and one that left the set loses it.
    pub fn set(&self, roots: Vec<String>) {
        let _ = self.sender.send(Message::Set(roots));
    }

    /// Drops every operating system watch and waits for the watch thread to
    /// end. Later calls to `set` do nothing.
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let _ = self.sender.send(Message::Stop);
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An argument for Git in a test, without the `\\?\` prefix that
/// `canonicalize` gives a path on Windows. Git runs in such a folder, as
/// L1 Git does with `-C`, but cannot make a worktree or a clone at one.
#[cfg(test)]
fn for_git(arg: &str) -> String {
    match arg.strip_prefix(r"\\?\") {
        Some(rest) => rest
            .strip_prefix(r"UNC\")
            .map_or_else(|| rest.to_owned(), |share| format!(r"\\{share}")),
        None => arg.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use os::Watching;
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    #[derive(Default)]
    struct Record {
        applied: Vec<(PathBuf, Watching)>,
        dropped: bool,
    }

    struct Recording(Arc<Mutex<Record>>);

    impl Os for Recording {
        fn apply(&mut self, changes: Vec<(PathBuf, Watching)>) -> Vec<(PathBuf, String)> {
            self.0.lock().unwrap().applied.extend(changes);
            Vec::new()
        }
    }

    impl Drop for Recording {
        fn drop(&mut self) {
            self.0.lock().unwrap().dropped = true;
        }
    }

    fn eventually(what: &str, done: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_watch_applies_sets_on_its_thread_and_stop_drops_every_watch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .arg(&root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .unwrap();
        assert!(init.success());
        let coordinator = Arc::new(Coordinator::new(
            Limits::default(),
            temp.path().join("undo"),
        ));
        let record = Arc::new(Mutex::new(Record::default()));
        let os_record = Arc::clone(&record);
        let watch = Watch::start(coordinator, Box::new(|_| {}), move |_| {
            Ok(Box::new(Recording(os_record)) as Box<dyn Os>)
        });
        watch.set(vec![root.to_str().unwrap().to_owned()]);
        eventually("the watch", || !record.lock().unwrap().applied.is_empty());
        watch.stop();
        let record = record.lock().unwrap();
        assert!(record.dropped);
        assert!(
            record
                .applied
                .iter()
                .any(|(path, watching)| { *path == root && *watching != Watching::Not })
        );
        drop(record);
        watch.set(vec![]);
        watch.stop();
    }

    #[test]
    fn a_watch_whose_system_watcher_fails_still_stops() {
        let temp = tempfile::tempdir().unwrap();
        let coordinator = Arc::new(Coordinator::new(Limits::default(), temp.path()));
        let watch = Watch::start(coordinator, Box::new(|_| {}), |_| Err("no watcher".into()));
        watch.set(vec![temp.path().to_str().unwrap().to_owned()]);
        watch.stop();
    }

    #[test]
    fn git_gets_paths_without_the_verbatim_prefix() {
        assert_eq!(for_git(r"\\?\C:\Temp\linked"), r"C:\Temp\linked");
        assert_eq!(for_git(r"\\?\UNC\host\share\r"), r"\\host\share\r");
        assert_eq!(for_git("/tmp/linked"), "/tmp/linked");
        assert_eq!(for_git("--quiet"), "--quiet");
    }

    #[test]
    fn the_wire_types_keep_their_shape() {
        let request: WatchRequest = serde_json::from_str(r#"{"roots":["/r","/w"]}"#).unwrap();
        assert_eq!(request.roots, ["/r", "/w"]);
        assert!(serde_json::from_str::<WatchRequest>(r#"{"roots":[],"extra":1}"#).is_err());
        let change = RepositoryChange {
            root: "/r".into(),
            areas: vec![
                Area::Files,
                Area::Index,
                Area::Operation,
                Area::Refs,
                Area::Worktrees,
            ],
        };
        assert_eq!(
            serde_json::to_string(&change).unwrap(),
            r#"{"root":"/r","areas":["files","index","operation","refs","worktrees"]}"#
        );
    }
}
