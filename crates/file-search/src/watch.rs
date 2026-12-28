use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TrySendError};
use std::time::{Duration, Instant};

use notify::event::{MetadataKind, ModifyKind};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::index::{IndexReport, Indexer, check_cancel};
use crate::{Error, Scope, paths};

const QUEUE_CAPACITY: usize = 4_096;
const BATCH_WINDOW: Duration = Duration::from_millis(100);
const CANCEL_INTERVAL: Duration = Duration::from_secs(1);
const HEALTHY_RESCAN: Duration = Duration::from_secs(60 * 60);
const DEGRADED_RESCAN: Duration = Duration::from_secs(120);
const REPAIR_COOLDOWN: Duration = Duration::from_secs(30);

/// Status after the initial scan or a recovery scan in watch mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchReport {
    /// Summary of the committed snapshot.
    pub index: IndexReport,
    /// Roots that could not subscribe to notifications and rely on rescans.
    pub unwatched_roots: usize,
    /// Time spent subscribing and scanning.
    pub duration: Duration,
}

/// Committed snapshots and updates delivered by the live indexer.
#[derive(Clone, Copy, Debug)]
pub enum WatchUpdate {
    /// A previous snapshot of the requested scope can be queried during repair.
    Cached(i64),
    /// A full scan committed for this scope revision.
    Scanned(i64, WatchReport),
    /// A batch of filesystem changes committed.
    Changed,
}

impl Indexer {
    /// Watches the supplied scope, or resumes the last committed one if `None`.
    /// Call this on a worker thread. The callback reports the initial snapshot
    /// and each repair scan. Setting `cancel` exits and rolls back unfinished work.
    pub fn watch(
        &mut self,
        scope: Option<&Scope>,
        cancel: &AtomicBool,
        mut report: impl FnMut(WatchReport),
    ) -> Result<(), Error> {
        self.watch_updates(scope, cancel, |update| {
            if let WatchUpdate::Scanned(_, scan) = update {
                report(scan);
            }
        })
    }

    /// Watches a scope and reports reusable snapshots and incremental updates.
    pub fn watch_updates(
        &mut self,
        scope: Option<&Scope>,
        cancel: &AtomicBool,
        mut report: impl FnMut(WatchUpdate),
    ) -> Result<(), Error> {
        let previous = match self.saved_scope() {
            Ok(previous) => Some(previous),
            Err(Error::NotIndexed) => None,
            Err(error) => return Err(error),
        };
        let saved;
        let mut epoch = None;
        let original = match scope {
            Some(scope) => {
                if let Some((committed, generation)) = &previous
                    && committed == scope
                {
                    epoch = Some(*generation);
                }
                scope
            }
            None => {
                let (previous, generation) = previous.ok_or(Error::NotIndexed)?;
                saved = previous;
                epoch = Some(generation);
                &saved
            }
        };
        let effective = Arc::new(self.effective_scope(original)?);
        if let Some(revision) = epoch {
            report(WatchUpdate::Cached(revision));
        }
        loop {
            check_cancel(cancel)?;
            let started = Instant::now();
            // Subscribe before reconciling so startup and overflow recovery do
            // not lose changes made while a large tree is being enumerated.
            let mut notifications = Notifications::start(Arc::clone(&effective));
            let (index, generation) = self.full_scan(
                &effective,
                epoch.is_none().then_some(original),
                epoch,
                cancel,
            )?;
            epoch = Some(generation);
            report(WatchUpdate::Scanned(
                generation,
                WatchReport {
                    index,
                    unwatched_roots: notifications.unwatched_roots,
                    duration: started.elapsed(),
                },
            ));
            let delay = if notifications.unwatched_roots == 0 {
                HEALTHY_RESCAN
            } else {
                DEGRADED_RESCAN
            };
            let scanned = Instant::now();
            let deadline = scanned + delay;
            while Instant::now() < deadline {
                check_cancel(cancel)?;
                match notifications.next_batch(deadline) {
                    Batch::Paths(paths) => {
                        self.reconcile(&effective, generation, &paths, cancel)?;
                        report(WatchUpdate::Changed);
                    }
                    Batch::Idle => (),
                    Batch::Rescan => {
                        // Event storms can overflow a queue while a repair is
                        // underway. Keep serving the snapshot rather than
                        // repeatedly crawling the same disk without a pause.
                        while let Some(wait) =
                            (scanned + REPAIR_COOLDOWN).checked_duration_since(Instant::now())
                        {
                            check_cancel(cancel)?;
                            std::thread::sleep(wait.min(CANCEL_INTERVAL));
                        }
                        break;
                    }
                }
            }
        }
    }
}

enum Batch {
    Idle,
    Rescan,
    Paths(HashSet<PathBuf>),
}

struct Notifications {
    _watcher: Option<RecommendedWatcher>,
    events: Receiver<Event>,
    rescan: Arc<AtomicBool>,
    unwatched_roots: usize,
}

impl Notifications {
    fn start(scope: Arc<Scope>) -> Self {
        let (send, events) = mpsc::sync_channel(QUEUE_CAPACITY);
        let rescan = Arc::new(AtomicBool::new(false));
        let on_overflow = Arc::clone(&rescan);
        let unwatched_scope = Arc::clone(&scope);
        let config = Config::default().with_follow_symlinks(false);
        let mut watcher = RecommendedWatcher::new(
            move |event: notify::Result<Event>| match event {
                Ok(mut event) if !event.need_rescan() => {
                    if !affects_paths(event.kind) {
                        return;
                    }
                    event
                        .paths
                        .retain(|path| unwatched_scope.accepts_event(path));
                    if !event.paths.is_empty()
                        && let Err(TrySendError::Full(_)) = send.try_send(event)
                    {
                        on_overflow.store(true, Ordering::Relaxed);
                    }
                }
                _ => on_overflow.store(true, Ordering::Relaxed),
            },
            config,
        )
        .ok();
        let unwatched_roots = match &mut watcher {
            Some(watcher) => scope
                .roots
                .iter()
                .filter(|root| !scope.excludes(root))
                .filter(|root| {
                    paths::checked_target(root, root, true).is_err()
                        || watcher.watch(root, RecursiveMode::Recursive).is_err()
                })
                .count(),
            None => scope.roots.len(),
        };
        Self {
            _watcher: watcher,
            events,
            rescan,
            unwatched_roots,
        }
    }

    fn next_batch(&mut self, deadline: Instant) -> Batch {
        if self.rescan.load(Ordering::Relaxed) {
            return Batch::Rescan;
        }
        let wait = CANCEL_INTERVAL.min(deadline.saturating_duration_since(Instant::now()));
        let first = match self.events.recv_timeout(wait) {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => return Batch::Idle,
            Err(RecvTimeoutError::Disconnected) => {
                // No native watcher could be created. Only the periodic
                // reconciliation is active, so do not spin on the channel.
                std::thread::sleep(wait);
                return Batch::Idle;
            }
        };
        let mut paths: HashSet<_> = first.paths.into_iter().collect();
        let end = Instant::now() + BATCH_WINDOW;
        for _ in 1..QUEUE_CAPACITY {
            if self.rescan.load(Ordering::Relaxed) {
                return Batch::Rescan;
            }
            let Some(remaining) = end.checked_duration_since(Instant::now()) else {
                break;
            };
            match self.events.recv_timeout(remaining) {
                Ok(event) => paths.extend(event.paths),
                Err(_) => break,
            }
        }
        Batch::Paths(paths)
    }
}

fn affects_paths(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::Any
            | EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Modify(ModifyKind::Metadata(
                MetadataKind::Permissions | MetadataKind::Ownership
            ))
    )
    // Native backends may report generic Modify for content writes; those do
    // not invalidate a name index. Ambiguous metadata is covered by rescans.
}
