use super::{Area, classify::Touched};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A burst ends this long after its last event.
pub(super) const QUIET: Duration = Duration::from_millis(300);
/// Under steady churn a burst ends this long after its first event.
pub(super) const LONGEST: Duration = Duration::from_secs(2);
/// How often a burst that ended looks again for a Git lock file it saw.
pub(super) const LOCK_POLL: Duration = Duration::from_millis(50);
/// After this long from its first event, a burst ends even while a lock file
/// it saw remains, so a stale lock cannot hold changes back forever.
pub(super) const LOCK_WAIT: Duration = Duration::from_secs(10);

/// One watched worktree's debounce: `Quiet` until an event, then `Collecting`
/// until the burst ends. Time comes in as arguments, so tests drive it with
/// their own clock.
#[derive(Debug, Default)]
pub(super) enum Burst {
    #[default]
    Quiet,
    Collecting(Collecting),
}

#[derive(Debug)]
pub(super) struct Collecting {
    first: Instant,
    last: Instant,
    recheck: Option<Instant>,
    locks: BTreeSet<PathBuf>,
    batch: Batch,
}

/// What one burst touched.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Batch {
    pub(super) areas: BTreeSet<Area>,
    /// Working tree paths that still need the ignore and nested-repository
    /// check. A burst ends at most `LONGEST` after it began (`LOCK_WAIT`
    /// while a lock remains), which bounds how many paths it gathers.
    pub(super) files: BTreeSet<PathBuf>,
    /// An event that lost its paths: the working tree counts as changed.
    pub(super) unchecked: bool,
}

impl Burst {
    pub(super) fn note(&mut self, now: Instant, touched: Touched) {
        if touched == Touched::Ignored {
            return;
        }
        let collecting = self.collecting(now);
        let batch = &mut collecting.batch;
        match touched {
            Touched::Area(area) => {
                batch.areas.insert(area);
            }
            Touched::File(_) if batch.unchecked => {}
            Touched::File(path) => {
                batch.files.insert(path);
            }
            Touched::Lock(path) => {
                collecting.locks.insert(path);
            }
            Touched::Ignored => {}
        }
    }

    /// Marks every area as touched, for an event that says it lost others.
    pub(super) fn note_all(&mut self, now: Instant) {
        let batch = &mut self.collecting(now).batch;
        batch
            .areas
            .extend([Area::Index, Area::Operation, Area::Refs, Area::Worktrees]);
        batch.files.clear();
        batch.unchecked = true;
    }

    /// Starts or extends the burst without noting a change, for an event
    /// that changes what to watch but nothing to reread.
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "only Linux walks folders again")
    )]
    pub(super) fn touch(&mut self, now: Instant) {
        self.collecting(now);
    }

    fn collecting(&mut self, now: Instant) -> &mut Collecting {
        if let Self::Collecting(collecting) = self {
            collecting.last = collecting.last.max(now);
        } else {
            *self = Self::Collecting(Collecting {
                first: now,
                last: now,
                recheck: None,
                locks: BTreeSet::new(),
                batch: Batch::default(),
            });
        }
        match self {
            Self::Collecting(collecting) => collecting,
            Self::Quiet => unreachable!("a burst was just started"),
        }
    }

    /// When `poll` may next end this burst.
    pub(super) fn next(&self) -> Option<Instant> {
        match self {
            Self::Quiet => None,
            Self::Collecting(collecting) => Some(collecting.next()),
        }
    }

    /// Ends the burst once it is due and every lock file it saw is gone, or
    /// once `LOCK_WAIT` has passed.
    pub(super) fn poll(&mut self, now: Instant, exists: impl Fn(&Path) -> bool) -> Option<Batch> {
        let Self::Collecting(collecting) = self else {
            return None;
        };
        if now < collecting.next() {
            return None;
        }
        collecting.locks.retain(|lock| exists(lock));
        if !collecting.locks.is_empty() && now < collecting.first + LOCK_WAIT {
            collecting.recheck = Some(now + LOCK_POLL);
            return None;
        }
        match std::mem::take(self) {
            Self::Collecting(collecting) => Some(collecting.batch),
            Self::Quiet => None,
        }
    }
}

impl Collecting {
    fn next(&self) -> Instant {
        let due = (self.last + QUIET).min(self.first + LONGEST);
        self.recheck.map_or(due, |recheck| recheck.max(due))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Clock(Instant);

    impl Clock {
        fn new() -> Self {
            Self(Instant::now())
        }

        fn at(&self, millis: u64) -> Instant {
            self.0 + Duration::from_millis(millis)
        }
    }

    fn file(path: &str) -> Touched {
        Touched::File(PathBuf::from(path))
    }

    fn none(_: &Path) -> bool {
        false
    }

    #[test]
    fn a_quiet_burst_never_fires() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        assert_eq!(burst.next(), None);
        assert_eq!(burst.poll(clock.at(10_000), none), None);
        burst.note(clock.at(0), Touched::Ignored);
        assert_eq!(burst.next(), None);
    }

    #[test]
    fn a_burst_of_events_becomes_one_batch_after_the_quiet_delay() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        burst.note(clock.at(0), file("/r/a"));
        burst.note(clock.at(50), Touched::Area(Area::Refs));
        burst.note(clock.at(100), file("/r/a"));
        burst.note(clock.at(120), Touched::Area(Area::Index));
        burst.note(clock.at(150), Touched::Area(Area::Refs));
        assert_eq!(burst.next(), Some(clock.at(450)));
        assert_eq!(burst.poll(clock.at(449), none), None);
        let batch = burst.poll(clock.at(450), none).unwrap();
        assert_eq!(
            batch.areas.into_iter().collect::<Vec<_>>(),
            [Area::Index, Area::Refs]
        );
        assert_eq!(
            batch.files.into_iter().collect::<Vec<_>>(),
            [PathBuf::from("/r/a")]
        );
        assert!(!batch.unchecked);
        assert_eq!(burst.next(), None);
        assert_eq!(burst.poll(clock.at(10_000), none), None);
    }

    #[test]
    fn steady_churn_fires_at_the_longest_delay_then_starts_again() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        let mut fired = Vec::new();
        for millis in (0..5_000).step_by(100) {
            if let Some(batch) = burst.poll(clock.at(millis), none) {
                fired.push((millis, batch));
            }
            burst.note(clock.at(millis), file("/r/build.log"));
        }
        let times: Vec<_> = fired.iter().map(|(millis, _)| *millis).collect();
        assert_eq!(times, [2_000, 4_000]);
    }

    #[test]
    fn an_event_out_of_order_does_not_move_the_burst_back() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        burst.note(clock.at(200), Touched::Area(Area::Refs));
        burst.note(clock.at(100), Touched::Area(Area::Index));
        assert_eq!(burst.next(), Some(clock.at(500)));
    }

    #[test]
    fn a_burst_waits_until_every_lock_it_saw_is_gone() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        let lock = PathBuf::from("/r/.git/index.lock");
        burst.note(clock.at(0), Touched::Lock(lock.clone()));
        burst.note(clock.at(10), Touched::Area(Area::Index));
        let held = |path: &Path| path == lock;
        assert_eq!(burst.poll(clock.at(310), held), None);
        assert_eq!(burst.next(), Some(clock.at(360)));
        assert_eq!(burst.poll(clock.at(340), none), None);
        assert_eq!(burst.poll(clock.at(360), held), None);
        assert_eq!(burst.next(), Some(clock.at(410)));
        let batch = burst.poll(clock.at(410), none).unwrap();
        assert_eq!(batch.areas.into_iter().collect::<Vec<_>>(), [Area::Index]);
    }

    #[test]
    fn a_lock_that_is_already_gone_does_not_delay_the_burst() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        burst.note(clock.at(0), Touched::Lock("/r/.git/HEAD.lock".into()));
        burst.note(clock.at(5), Touched::Area(Area::Refs));
        assert!(burst.poll(clock.at(305), none).is_some());
    }

    #[test]
    fn a_stale_lock_holds_a_burst_back_for_at_most_the_lock_wait() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        burst.note(clock.at(0), Touched::Lock("/r/.git/index.lock".into()));
        burst.note(clock.at(0), file("/r/a"));
        let always = |_: &Path| true;
        let mut now = 300;
        while burst.poll(clock.at(now), always).is_none() {
            now += 50;
        }
        assert_eq!(now, 10_000);
    }

    #[test]
    fn a_burst_of_only_locks_ends_empty() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        burst.note(clock.at(0), Touched::Lock("/r/.git/index.lock".into()));
        assert_eq!(burst.poll(clock.at(300), none), Some(Batch::default()));
    }

    #[test]
    fn a_burst_keeps_every_path_for_the_check() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        for index in 0..30_000 {
            burst.note(clock.at(0), file(&format!("/r/node_modules/{index}")));
        }
        let batch = burst.poll(clock.at(300), none).unwrap();
        assert!(!batch.unchecked);
        assert_eq!(batch.files.len(), 30_000);
    }

    #[test]
    fn a_lost_event_marks_every_area() {
        let clock = Clock::new();
        let mut burst = Burst::default();
        burst.note(clock.at(0), file("/r/a"));
        burst.note_all(clock.at(0));
        burst.note(clock.at(0), file("/r/b"));
        let batch = burst.poll(clock.at(300), none).unwrap();
        assert_eq!(
            batch.areas.into_iter().collect::<Vec<_>>(),
            [Area::Index, Area::Operation, Area::Refs, Area::Worktrees]
        );
        assert!(batch.unchecked);
        assert!(batch.files.is_empty());
    }
}
