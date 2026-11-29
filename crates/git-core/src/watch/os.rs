use super::Message;
use notify::{
    Config, Event, EventKind, EventKindMask, PathOp, RecommendedWatcher, Watcher,
    event::{ModifyKind, RenameMode},
};
use std::{path::PathBuf, sync::mpsc::Sender, time::Instant};

/// Paths the operating system reports, already stripped of access and
/// metadata-only events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seen {
    /// When the operating system's callback delivered the event, before it
    /// waited behind other work on the watch thread.
    pub(super) at: Instant,
    pub(super) paths: Vec<PathBuf>,
    pub(super) what: What,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum What {
    /// Something at each path changed. `created` says it may be new, and
    /// `removed` that it went, deleted or moved away.
    Changed {
        created: bool,
        removed: bool,
    },
    /// The system dropped events at or below these paths, or everywhere
    /// when there are none.
    Lost,
    Failed(String),
}

/// The operating system's watches. Dropping it drops every watch.
pub(super) trait Os: Send {
    /// Applies each change in order and answers the paths that failed.
    fn apply(&mut self, changes: Vec<(PathBuf, Watching)>) -> Vec<(PathBuf, String)>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Watching {
    Recursive,
    /// The folder and its entries, not deeper.
    #[cfg_attr(
        not(any(target_os = "linux", test)),
        expect(dead_code, reason = "only Linux watches folders one by one")
    )]
    Folder,
    Not,
}

/// The platform's recommended watcher: FSEvents on macOS,
/// ReadDirectoryChangesW on Windows, inotify on Linux.
pub(super) struct Native(RecommendedWatcher);

impl Native {
    pub(super) fn start(sender: Sender<Message>) -> Result<Box<dyn Os>, String> {
        let config = Config::default()
            .with_follow_symlinks(false)
            .with_event_kinds(
                EventKindMask::CREATE
                    | EventKindMask::REMOVE
                    | EventKindMask::MODIFY_DATA
                    | EventKindMask::MODIFY_NAME,
            );
        let watcher = RecommendedWatcher::new(
            move |event: notify::Result<Event>| {
                if let Some(seen) = seen(Instant::now(), event) {
                    let _ = sender.send(Message::Seen(seen));
                }
            },
            config,
        )
        .map_err(|error| error.to_string())?;
        Ok(Box::new(Self(watcher)))
    }
}

impl Os for Native {
    fn apply(&mut self, changes: Vec<(PathBuf, Watching)>) -> Vec<(PathBuf, String)> {
        let mut operations: Vec<PathOp> = changes
            .into_iter()
            .map(|(path, watching)| match watching {
                Watching::Recursive => PathOp::watch_recursive(path),
                Watching::Folder => PathOp::watch_non_recursive(path),
                Watching::Not => PathOp::unwatch(path),
            })
            .collect();
        let mut failed = Vec::new();
        while !operations.is_empty() {
            match self.0.update_paths(std::mem::take(&mut operations)) {
                Ok(()) => break,
                Err(error) => {
                    // A path that is already gone cannot be unwatched, and
                    // needs no unwatching.
                    if let Some(PathOp::Watch(path, _)) = error.origin {
                        failed.push((path, error.source.to_string()));
                    }
                    operations = error.remaining;
                }
            }
        }
        failed
    }
}

fn seen(at: Instant, event: notify::Result<Event>) -> Option<Seen> {
    let event = match event {
        Ok(event) => event,
        Err(error) => {
            return Some(Seen {
                at,
                paths: error.paths.clone(),
                what: What::Failed(error.to_string()),
            });
        }
    };
    let what = if event.need_rescan() {
        What::Lost
    } else {
        match event.kind {
            EventKind::Access(_)
            | EventKind::Modify(ModifyKind::Metadata(_))
            | EventKind::Other => {
                return None;
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::From)) | EventKind::Remove(_) => {
                What::Changed {
                    created: false,
                    removed: true,
                }
            }
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_)) | EventKind::Any => {
                What::Changed {
                    created: true,
                    removed: false,
                }
            }
            EventKind::Modify(_) => What::Changed {
                created: false,
                removed: false,
            },
        }
    };
    Some(Seen {
        at,
        paths: event.paths,
        what,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind, DataChange, Flag, MetadataKind, RemoveKind};

    #[test]
    fn only_changes_and_losses_pass() {
        let at = Instant::now();
        let event = |kind| Ok(Event::new(kind).add_path("/r/a".into()));
        let changed = |created, removed| {
            Some(Seen {
                at,
                paths: vec!["/r/a".into()],
                what: What::Changed { created, removed },
            })
        };
        assert_eq!(seen(at, event(EventKind::Access(AccessKind::Any))), None);
        assert_eq!(
            seen(
                at,
                event(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)))
            ),
            None
        );
        assert_eq!(seen(at, event(EventKind::Other)), None);
        assert_eq!(
            seen(at, event(EventKind::Create(CreateKind::File))),
            changed(true, false)
        );
        assert_eq!(
            seen(
                at,
                event(EventKind::Modify(ModifyKind::Name(RenameMode::To)))
            ),
            changed(true, false)
        );
        assert_eq!(
            seen(
                at,
                event(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            ),
            changed(false, false)
        );
        assert_eq!(
            seen(at, event(EventKind::Remove(RemoveKind::Folder))),
            changed(false, true)
        );
        assert_eq!(
            seen(
                at,
                event(EventKind::Modify(ModifyKind::Name(RenameMode::From)))
            ),
            changed(false, true)
        );
        let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert_eq!(seen(at, Ok(lost)).map(|seen| seen.what), Some(What::Lost));
        let failed = notify::Error::generic("queue overflow").add_path("/r".into());
        let failed = seen(at, Err(failed)).unwrap();
        assert_eq!(failed.paths, [PathBuf::from("/r")]);
        assert!(matches!(failed.what, What::Failed(_)));
    }
}
