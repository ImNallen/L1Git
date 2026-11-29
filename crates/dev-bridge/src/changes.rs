use l1_git_core::RepositoryChange;
use std::{
    collections::VecDeque,
    sync::{Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How many changes the bridge keeps for a browser that polls late.
const KEPT: usize = 256;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangesRequest {
    /// Missing on a browser's first poll, which wants only what comes next.
    pub after: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesAnswer {
    pub next: u64,
    pub changes: Vec<RepositoryChange>,
}

/// The watcher's changes, numbered from 1, for `/api/changes` to long-poll.
#[derive(Default)]
pub struct Changes {
    log: Mutex<Log>,
    arrived: Condvar,
}

#[derive(Default)]
struct Log {
    last: u64,
    kept: VecDeque<(u64, RepositoryChange)>,
}

impl Changes {
    pub fn push(&self, change: RepositoryChange) {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        log.last += 1;
        let number = log.last;
        log.kept.push_back((number, change));
        if log.kept.len() > KEPT {
            log.kept.pop_front();
        }
        self.arrived.notify_all();
    }

    /// Every kept change numbered above `after`, waiting up to `wait` for
    /// one. No `after`, or one past the last change from a browser that
    /// polled an earlier bridge, counts as the last, so a reloaded page does
    /// not reread for changes it never missed.
    pub fn after(&self, after: Option<u64>, wait: Duration) -> ChangesAnswer {
        let until = Instant::now() + wait;
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        let after = after.map_or(log.last, |after| after.min(log.last));
        while log.last == after {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            log = self
                .arrived
                .wait_timeout(log, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        ChangesAnswer {
            next: log.last,
            changes: log
                .kept
                .iter()
                .filter(|(number, _)| *number > after)
                .map(|(_, change)| change.clone())
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use l1_git_core::Area;
    use std::{sync::Arc, thread};

    fn change(root: &str) -> RepositoryChange {
        RepositoryChange {
            root: root.into(),
            areas: vec![Area::Files],
        }
    }

    #[test]
    fn a_poll_answers_what_came_after_its_number() {
        let changes = Changes::default();
        changes.push(change("/a"));
        changes.push(change("/b"));
        assert_eq!(
            changes.after(Some(0), Duration::ZERO),
            ChangesAnswer {
                next: 2,
                changes: vec![change("/a"), change("/b")],
            }
        );
        assert_eq!(
            changes.after(Some(1), Duration::ZERO).changes,
            [change("/b")]
        );
        assert_eq!(
            changes.after(Some(2), Duration::from_millis(20)),
            ChangesAnswer {
                next: 2,
                changes: vec![],
            }
        );
        assert_eq!(changes.after(Some(99), Duration::ZERO).next, 2);
        assert_eq!(
            changes.after(None, Duration::ZERO),
            ChangesAnswer {
                next: 2,
                changes: vec![],
            }
        );
    }

    #[test]
    fn a_held_poll_wakes_for_the_next_change() {
        let changes = Arc::new(Changes::default());
        let poller = {
            let changes = Arc::clone(&changes);
            thread::spawn(move || changes.after(Some(0), Duration::from_secs(20)))
        };
        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        changes.push(change("/a"));
        let answer = poller.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(answer.next, 1);
        assert_eq!(answer.changes, [change("/a")]);
    }

    #[test]
    fn only_the_latest_changes_are_kept() {
        let changes = Changes::default();
        for index in 0..KEPT + 10 {
            changes.push(change(&format!("/{index}")));
        }
        let answer = changes.after(Some(0), Duration::ZERO);
        assert_eq!(answer.next, (KEPT + 10) as u64);
        assert_eq!(answer.changes.len(), KEPT);
        assert_eq!(answer.changes[0], change("/10"));
    }
}
