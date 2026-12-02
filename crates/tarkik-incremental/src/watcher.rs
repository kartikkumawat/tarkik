//! Filesystem watcher integrating `notify` with the incremental runtime.

use anyhow::Result;
use crossbeam_channel::{bounded, Receiver};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::runtime::IncrementalRuntime;

/// Bounded capacity for incremental watcher event queue.
const WATCHER_CHANNEL_CAPACITY: usize = 1024;

/// Debounced filesystem watcher that feeds file change events into the incremental runtime.
pub struct RepoWatcher {
    _watcher: RecommendedWatcher,
    event_receiver: Receiver<notify::Result<Event>>,
    root_path: PathBuf,
}

impl RepoWatcher {
    /// Initializes a recursive watcher on the specified repository directory.
    pub fn new(root_path: impl Into<PathBuf>) -> Result<Self> {
        let root_path = root_path.into();
        let (tx, rx) = bounded(WATCHER_CHANNEL_CAPACITY);

        let mut watcher = RecommendedWatcher::new(
            move |res| {
                let _ = tx.try_send(res);
            },
            Config::default().with_poll_interval(Duration::from_millis(50)),
        )?;

        watcher.watch(&root_path, RecursiveMode::Recursive)?;

        Ok(Self {
            _watcher: watcher,
            event_receiver: rx,
            root_path,
        })
    }

    /// Processes any pending filesystem events non-blockingly, syncing changes into the runtime.
    pub fn process_events(&self, runtime: &Arc<IncrementalRuntime>) -> usize {
        let mut processed = 0;

        while let Ok(Ok(event)) = self.event_receiver.try_recv() {
            for path in event.paths {
                if should_ignore(&path) {
                    continue;
                }

                let Ok(relative) = path.strip_prefix(&self.root_path) else {
                    continue;
                };
                let rel_str = relative.to_string_lossy().replace('\\', "/");

                match event.kind {
                    EventKind::Modify(_) | EventKind::Create(_) => {
                        if path.is_file() {
                            if let Ok(content) = std::fs::read_to_string(&path) {
                                if runtime.apply_file_content(&rel_str, &content).is_ok() {
                                    processed += 1;
                                }
                            }
                        }
                    }
                    EventKind::Remove(_) => {
                        if let Some(file_id) = runtime.get_file_id(&rel_str) {
                            if runtime.remove_file(file_id).is_ok() {
                                processed += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        processed
    }
}

/// Returns true if a path should be ignored by the file watcher (e.g. git, target, temporary files).
fn should_ignore(path: &Path) -> bool {
    let s = path.to_string_lossy().replace('\\', "/");
    s.contains("/.git/")
        || s.contains("/target/")
        || s.contains("/.agent/")
        || s.ends_with(".tmp")
        || s.ends_with(".swp")
}
