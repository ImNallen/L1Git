use super::{Gate, lock_ignoring_poison, lock_until};
use std::{
    collections::{HashMap, VecDeque},
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// A repository's locks. The write lock is private so every writer goes
/// through `write_lock`, which a running index refresh watches and stops for.
/// The gate is private so every holder that writes is counted in `activity`.
#[derive(Default)]
pub(super) struct Locks {
    gate: Mutex<Gate>,
    write: Mutex<()>,
    wanted: AtomicUsize,
    activity: Activity,
}

impl Locks {
    pub(super) fn write_lock(&self) -> Held<'_, ()> {
        self.activity.hold(self.wait_for_write(), Hold::Write)
    }

    /// The write lock for a read that takes it only so that no write runs
    /// beside it. It waits and blocks exactly like `write_lock`, but it is not
    /// counted, because it changes nothing in the repository.
    pub(super) fn write_lock_to_read(&self) -> MutexGuard<'_, ()> {
        self.wait_for_write()
    }

    fn wait_for_write(&self) -> MutexGuard<'_, ()> {
        self.wanted.fetch_add(1, Ordering::SeqCst);
        let write = lock_ignoring_poison(&self.write);
        self.wanted.fetch_sub(1, Ordering::SeqCst);
        write
    }

    /// Only an index refresh takes the write lock this way, so it counts as
    /// a refresh of the index of the worktree whose git dir is `git_dir`,
    /// not as a write.
    pub(super) fn try_write(&self, git_dir: &Path) -> Option<Held<'_, ()>> {
        let write = match self.write.try_lock() {
            Ok(write) => write,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return None,
        };
        Some(self.activity.hold(write, Hold::Refresh(git_dir.to_owned())))
    }

    pub(super) fn wanted(&self) -> bool {
        self.wanted.load(Ordering::SeqCst) > 0
    }

    pub(super) fn gate(&self) -> Held<'_, Gate> {
        self.activity
            .hold(lock_ignoring_poison(&self.gate), Hold::Gate)
    }

    /// The gate for a read that takes it only so that no fetch, push, or
    /// fast-forward runs beside it. It waits and blocks exactly like `gate`,
    /// but it is not counted.
    pub(super) fn gate_to_read(&self) -> MutexGuard<'_, Gate> {
        lock_ignoring_poison(&self.gate)
    }

    /// `gate`, waiting until `until`, or for as long as it takes without one.
    pub(super) fn gate_until(&self, until: Option<Instant>) -> Option<Held<'_, Gate>> {
        lock_until(&self.gate, until).map(|gate| self.activity.hold(gate, Hold::Gate))
    }

    pub(super) fn activity(&self) -> OwnActivity {
        lock_ignoring_poison(&self.activity.marks).clone()
    }
}

/// When L1 Git itself wrote to one repository. A write may touch anything,
/// an index refresh only the index of the worktree it refreshes, and the gate
/// alone (a fetch or push) only remote-tracking refs and tags, so the watcher
/// can tell L1 Git's own disk changes from outside ones. A read that takes a
/// lock only to see a consistent repository is not here.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct OwnActivity {
    pub(crate) write: Mark,
    /// By the canonical git dir of the refreshed worktree.
    pub(crate) refresh: HashMap<PathBuf, Mark>,
    pub(crate) gate: Mark,
}

/// When one kind of hold was held: since when, if it is held now, and the
/// last few holds that ended. Overlapping holders make one hold.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Mark {
    holders: usize,
    since: Option<Instant>,
    ended: VecDeque<(Instant, Instant)>,
}

/// How many ended holds a mark keeps, so an event that waited behind a later
/// hold still finds the hold it belongs to.
const ENDED_KEPT: usize = 8;

#[cfg_attr(not(test), expect(dead_code, reason = "the watcher reads it"))]
impl Mark {
    /// Whether something that happened at `at` could be this hold's work:
    /// `at` falls inside a hold, from its start until `tail` after its
    /// release, or inside the hold still running. An event from before a
    /// hold started is not its work, however late it is looked at.
    pub(crate) fn covers(&self, at: Instant, tail: Duration) -> bool {
        self.since.is_some_and(|since| since <= at)
            || self.ended.iter().any(|(start, released)| {
                *start <= at && at.saturating_duration_since(*released) < tail
            })
    }

    /// When the last hold that ended let go.
    #[cfg(test)]
    pub(crate) fn released(&self) -> Option<Instant> {
        self.ended.back().map(|(_, released)| *released)
    }

    fn begin(&mut self, now: Instant) {
        if self.holders == 0 {
            self.since = Some(now);
        }
        self.holders += 1;
    }

    fn end(&mut self, now: Instant) {
        self.holders -= 1;
        if self.holders > 0 {
            return;
        }
        if let Some(since) = self.since.take() {
            if self.ended.len() == ENDED_KEPT {
                self.ended.pop_front();
            }
            self.ended.push_back((since, now));
        }
    }
}

#[derive(Debug, Clone)]
enum Hold {
    Write,
    Refresh(PathBuf),
    Gate,
}

#[derive(Default)]
struct Activity {
    marks: Mutex<OwnActivity>,
}

impl Activity {
    fn hold<'a, T>(&'a self, guard: MutexGuard<'a, T>, hold: Hold) -> Held<'a, T> {
        let now = Instant::now();
        self.mark(&hold, |mark| mark.begin(now));
        Held {
            guard,
            activity: self,
            hold,
        }
    }

    fn mark(&self, hold: &Hold, change: impl FnOnce(&mut Mark)) {
        let mut marks = lock_ignoring_poison(&self.marks);
        change(match hold {
            Hold::Write => &mut marks.write,
            Hold::Refresh(git_dir) => marks.refresh.entry(git_dir.clone()).or_default(),
            Hold::Gate => &mut marks.gate,
        });
    }
}

/// A held lock, counted in its repository's activity until it is dropped.
pub(super) struct Held<'a, T> {
    guard: MutexGuard<'a, T>,
    activity: &'a Activity,
    hold: Hold,
}

impl<T> Deref for Held<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> DerefMut for Held<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> Drop for Held<'_, T> {
    fn drop(&mut self) {
        let released = Instant::now();
        self.activity.mark(&self.hold, |mark| mark.end(released));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Coordinator, Limits};
    use std::{path::Path, sync::Arc, thread};

    #[test]
    fn each_hold_counts_its_holders_and_when_it_started_and_let_go() {
        let locks = Locks::default();
        let git_dir = Path::new("/r/.git");
        assert_eq!(locks.activity(), OwnActivity::default());
        let before = Instant::now();
        let gate = locks.gate();
        let write = locks.write_lock();
        let held = locks.activity();
        assert_eq!(held.gate.holders, 1);
        assert_eq!(held.write.holders, 1);
        assert!(held.write.since.unwrap() >= before);
        assert!(held.refresh.is_empty());
        assert!(locks.try_write(git_dir).is_none());
        assert!(locks.activity().refresh.is_empty());
        drop(write);
        let refresh = locks.try_write(git_dir).unwrap();
        assert_eq!(locks.activity().refresh[git_dir].holders, 1);
        drop(refresh);
        drop(gate);
        let released = locks.activity();
        assert_eq!(released.write.holders, 0);
        assert_eq!(released.write.since, None);
        assert_eq!(released.refresh[git_dir].holders, 0);
        assert_eq!(released.gate.holders, 0);
        let (started, let_go) = released.refresh[git_dir].ended[0];
        assert!(started >= released.write.ended[0].1);
        assert!(released.gate.released().unwrap() >= let_go);
    }

    #[test]
    fn overlapping_holders_make_one_hold_and_only_a_few_ended_holds_are_kept() {
        let at = Instant::now();
        let mut mark = Mark::default();
        mark.begin(at);
        mark.begin(at + Duration::from_millis(10));
        mark.end(at + Duration::from_millis(20));
        assert_eq!(mark.since, Some(at));
        mark.end(at + Duration::from_millis(30));
        assert_eq!(mark.since, None);
        assert_eq!(mark.ended, [(at, at + Duration::from_millis(30))]);
        for hold in 1..=ENDED_KEPT as u64 {
            mark.begin(at + Duration::from_secs(hold));
            mark.end(at + Duration::from_secs(hold));
        }
        assert_eq!(mark.ended.len(), ENDED_KEPT);
        assert_eq!(mark.ended[0].0, at + Duration::from_secs(1));
    }

    #[test]
    fn a_mark_covers_each_hold_from_its_start_to_a_tail_after_its_release() {
        let at = Instant::now();
        let ms = Duration::from_millis;
        let tail = ms(250);
        assert!(!Mark::default().covers(at, tail));
        let mut mark = Mark::default();
        mark.begin(at);
        assert!(mark.covers(at, tail));
        assert!(mark.covers(at + Duration::from_secs(60), tail));
        assert!(
            !mark.covers(at - ms(5), tail),
            "an event from before the hold started is not its work"
        );
        mark.end(at + ms(100));
        assert!(mark.covers(at, tail));
        assert!(mark.covers(at + ms(100), tail));
        assert!(mark.covers(at + ms(349), tail));
        assert!(!mark.covers(at + ms(350), tail));
        assert!(!mark.covers(at - ms(5), tail));
        mark.begin(at + ms(1000));
        mark.end(at + ms(1100));
        assert!(
            mark.covers(at + ms(50), tail),
            "an earlier hold still counts"
        );
        assert!(
            !mark.covers(at + ms(600), tail),
            "nor does the gap between holds"
        );
        assert!(mark.covers(at + ms(1200), tail));
    }

    #[test]
    fn a_read_under_the_locks_waits_like_a_write_but_is_not_counted() {
        let locks = Arc::new(Locks::default());
        let gate = locks.gate_to_read();
        let write = locks.write_lock_to_read();
        assert_eq!(locks.activity(), OwnActivity::default());
        assert!(locks.try_write(Path::new("/r/.git")).is_none());
        let waiter = {
            let locks = Arc::clone(&locks);
            thread::spawn(move || locks.gate_until(Some(Instant::now())).is_none())
        };
        assert!(waiter.join().unwrap());
        let writer = {
            let locks = Arc::clone(&locks);
            thread::spawn(move || drop(locks.write_lock()))
        };
        while !locks.wanted() {
            thread::yield_now();
        }
        drop(write);
        writer.join().unwrap();
        drop(gate);
        let activity = locks.activity();
        assert_eq!(activity.gate, Mark::default());
        assert_eq!(activity.write.ended.len(), 1);
    }

    #[test]
    fn a_coordinator_reports_activity_without_adding_a_repository() {
        let undo = tempfile::tempdir().unwrap();
        let coordinator = Coordinator::new(Limits::default(), undo.path());
        let common_dir = Path::new("/nowhere/.git");
        assert_eq!(coordinator.own_activity(common_dir), OwnActivity::default());
        assert!(lock_ignoring_poison(&coordinator.repositories).is_empty());
        let locks = coordinator.locks(common_dir);
        let _gate = locks.gate();
        assert_eq!(coordinator.own_activity(common_dir).gate.holders, 1);
        assert_eq!(coordinator.own_activity(common_dir).write.holders, 0);
    }

    #[test]
    fn reads_under_a_coordinator_s_locks_are_not_its_own_activity() {
        let undo = tempfile::tempdir().unwrap();
        let coordinator = Coordinator::new(Limits::default(), undo.path());
        let common_dir = Path::new("/nowhere/.git");
        coordinator.read_under_gate(common_dir, || {
            coordinator.read_under_write_lock(common_dir, || {
                assert_eq!(coordinator.own_activity(common_dir), OwnActivity::default());
            });
        });
        assert_eq!(coordinator.own_activity(common_dir), OwnActivity::default());
        coordinator.writing(common_dir, || {
            assert_eq!(coordinator.own_activity(common_dir).write.holders, 1);
        });
    }

    #[test]
    fn counting_keeps_the_gate_and_write_lock_exclusive() {
        let locks = Arc::new(Locks::default());
        let gate = locks.gate();
        let waiter = {
            let locks = Arc::clone(&locks);
            thread::spawn(move || locks.gate_until(Some(Instant::now())).is_none())
        };
        assert!(waiter.join().unwrap());
        drop(gate);
        assert!(locks.gate_until(Some(Instant::now())).is_some());
        let writers: Vec<_> = (0..4)
            .map(|_| {
                let locks = Arc::clone(&locks);
                thread::spawn(move || {
                    let _write = locks.write_lock();
                    assert_eq!(locks.activity().write.holders, 1);
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        assert_eq!(locks.activity().write.holders, 0);
    }
}
