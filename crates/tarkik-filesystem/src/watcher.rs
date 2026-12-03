use crate::error::FilesystemError;
use crate::filter::{SecretDetector, SourceFileType};
use crate::hasher::ContentHasher;
use crate::path::normalize_relative_path;
use crate::scanner::DiscoveredFile;
use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender, TrySendError};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tarkik_core::RevisionId;

/// Bounded capacity for raw and debounced watcher event channels.
pub const WATCHER_CHANNEL_CAPACITY: usize = 1024;

/// Minimum age (`now - mtime > 1s`) required before Git's racy-file metadata gate skips hashing.
const RACY_FILE_THRESHOLD_NANOS: u128 = 1_000_000_000;

/// Categorized file change event emitted by the repository watcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileEvent {
    /// A new source file was created and hashed.
    Created(DiscoveredFile),
    /// An existing file's content BLAKE3 hash changed.
    Modified(DiscoveredFile),
    /// A source file was removed or unlinked from the repository.
    Deleted(String),
}

/// Configuration settings for repository filesystem watching.
#[derive(Clone, Debug)]
pub struct WatcherConfig {
    /// Debounce duration to absorb rapid editor write/save bursts (default: 60ms).
    pub debounce_duration: Duration,
    /// Whether to automatically exclude known secret and credential files (default: true).
    pub exclude_secrets: bool,
    /// Additional exclusion directories/patterns.
    pub custom_exclusions: Vec<String>,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            debounce_duration: Duration::from_millis(60),
            exclude_secrets: true,
            custom_exclusions: crate::scanner::DEFAULT_EXCLUSIONS
                .iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }
}

/// High-performance debounced repository watcher with BLAKE3 content-hash deduplication.
///
/// Implements Section 4.11 of the Tarkik Engine technical specification:
/// - Event deduplication and burst absorption.
/// - Content re-hashing: spurious touch/metadata-only events without byte changes are discarded.
/// - Secret and ignore file exclusion.
pub struct RepositoryWatcher {
    _watcher: RecommendedWatcher,
    event_receiver: Receiver<FileEvent>,
    repo_root: PathBuf,
    known_revisions: Arc<RwLock<HashMap<String, RevisionId>>>,
}

impl RepositoryWatcher {
    /// Starts watching `repo_root` using default configuration and seeded with an optional known baseline.
    pub fn new(
        repo_root: &Path,
        baseline: Option<&[DiscoveredFile]>,
    ) -> Result<Self, FilesystemError> {
        Self::with_config(repo_root, WatcherConfig::default(), baseline)
    }

    /// Starts watching `repo_root` with custom configuration and known revision baseline.
    pub fn with_config(
        repo_root: &Path,
        config: WatcherConfig,
        baseline: Option<&[DiscoveredFile]>,
    ) -> Result<Self, FilesystemError> {
        if !repo_root.is_dir() {
            return Err(FilesystemError::InvalidRepositoryRoot(
                repo_root.to_path_buf(),
            ));
        }

        let canonical_root = repo_root.canonicalize().map_err(|e| FilesystemError::Io {
            path: repo_root.to_path_buf(),
            source: e,
        })?;

        let known_revisions: HashMap<String, RevisionId> = baseline
            .map(|files| {
                files
                    .iter()
                    .map(|f| (f.relative_path.clone(), f.revision.clone()))
                    .collect()
            })
            .unwrap_or_default();

        let known_revisions = Arc::new(RwLock::new(known_revisions));
        let (out_tx, out_rx) = bounded::<FileEvent>(WATCHER_CHANNEL_CAPACITY);
        let (raw_tx, raw_rx) = bounded::<notify::Result<Event>>(WATCHER_CHANNEL_CAPACITY);

        let mut watcher = RecommendedWatcher::new(
            move |res| {
                let _ = raw_tx.try_send(res);
            },
            Config::default().with_poll_interval(config.debounce_duration),
        )
        .map_err(|e| FilesystemError::Watcher(e.to_string()))?;

        watcher
            .watch(&canonical_root, RecursiveMode::Recursive)
            .map_err(|e| FilesystemError::Watcher(e.to_string()))?;

        // Background debouncer thread
        let thread_root = canonical_root.clone();
        let thread_revisions = Arc::clone(&known_revisions);
        let thread_config = config.clone();

        std::thread::Builder::new()
            .name("tarkik-fs-watcher".to_string())
            .spawn(move || {
                run_debounced_event_loop(
                    raw_rx,
                    out_tx,
                    thread_root,
                    thread_revisions,
                    thread_config,
                );
            })
            .map_err(|e| FilesystemError::Io {
                path: canonical_root.clone(),
                source: e,
            })?;

        Ok(Self {
            _watcher: watcher,
            event_receiver: out_rx,
            repo_root: canonical_root,
            known_revisions,
        })
    }

    /// Access the crossbeam channel receiver for stream processing.
    pub fn receiver(&self) -> &Receiver<FileEvent> {
        &self.event_receiver
    }

    /// Non-blockingly polls and consumes all currently queued file events.
    pub fn poll_events(&self) -> Vec<FileEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.event_receiver.try_recv() {
            events.push(event);
        }
        events
    }

    /// The canonical root directory being watched.
    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    /// Current snapshot of known relative paths and their content hashes.
    pub fn current_revisions(&self) -> HashMap<String, RevisionId> {
        self.known_revisions.read().clone()
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum PendingOp {
    Upsert,
    Remove,
}

#[inline]
fn metadata_signature(meta: &std::fs::Metadata) -> Option<(u64, u128)> {
    let mtime = meta.modified().ok()?;
    let dur = mtime.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), dur.as_nanos()))
}

#[inline]
fn is_racy_clean(meta: &std::fs::Metadata, tracked: (u64, u128), now_nanos: u128) -> bool {
    let Some((size, mtime_nanos)) = metadata_signature(meta) else {
        return false;
    };
    (size, mtime_nanos) == tracked
        && now_nanos.saturating_sub(mtime_nanos) > RACY_FILE_THRESHOLD_NANOS
}

fn file_event_key(event: &FileEvent) -> &str {
    match event {
        FileEvent::Created(f) | FileEvent::Modified(f) => &f.relative_path,
        FileEvent::Deleted(p) => p,
    }
}

fn coalesce_outgoing(coalesced_out: &mut HashMap<String, FileEvent>, incoming: FileEvent) {
    let key = file_event_key(&incoming).to_owned();
    match (coalesced_out.remove(&key), incoming) {
        (Some(FileEvent::Created(_)), FileEvent::Modified(f)) => {
            coalesced_out.insert(key, FileEvent::Created(f));
        }
        (Some(FileEvent::Created(_)), FileEvent::Deleted(_)) => {
            // Created and deleted before consumer drained -> net no-op.
        }
        (_, ev) => {
            coalesced_out.insert(key, ev);
        }
    }
}

fn flush_coalesced_outgoing(
    out_tx: &Sender<FileEvent>,
    coalesced_out: &mut HashMap<String, FileEvent>,
) -> bool {
    let keys: Vec<String> = coalesced_out.keys().cloned().collect();
    for key in keys {
        if let Some(ev) = coalesced_out.remove(&key) {
            match out_tx.try_send(ev) {
                Ok(()) => {}
                Err(TrySendError::Full(returned)) => {
                    coalesced_out.insert(key, returned);
                    return true;
                }
                Err(TrySendError::Disconnected(_)) => return false,
            }
        }
    }
    true
}

fn emit_with_backpressure(
    out_tx: &Sender<FileEvent>,
    coalesced_out: &mut HashMap<String, FileEvent>,
    event: FileEvent,
) -> bool {
    if !flush_coalesced_outgoing(out_tx, coalesced_out) {
        return false;
    }
    if !coalesced_out.is_empty() {
        coalesce_outgoing(coalesced_out, event);
        return true;
    }
    match out_tx.try_send(event) {
        Ok(()) => true,
        Err(TrySendError::Full(returned)) => {
            coalesce_outgoing(coalesced_out, returned);
            true
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}

fn record_raw_event(
    event: Event,
    pending: &mut HashMap<PathBuf, PendingOp>,
    config: &WatcherConfig,
) {
    let op = match event.kind {
        EventKind::Create(_) | EventKind::Modify(_) => PendingOp::Upsert,
        EventKind::Remove(_) => PendingOp::Remove,
        _ => return,
    };
    for path in event.paths {
        if !should_ignore_path(&path, config) {
            pending.insert(path, op);
        }
    }
}

/// Internal debouncing, coalescing backpressure, and racy-file gated content re-hashing loop.
fn run_debounced_event_loop(
    raw_rx: Receiver<notify::Result<Event>>,
    out_tx: Sender<FileEvent>,
    repo_root: PathBuf,
    known_revisions: Arc<RwLock<HashMap<String, RevisionId>>>,
    config: WatcherConfig,
) {
    let mut tracked_meta: HashMap<String, (u64, u128)> = HashMap::new();
    let mut pending: HashMap<PathBuf, PendingOp> = HashMap::new();
    let mut coalesced_out: HashMap<String, FileEvent> = HashMap::new();

    loop {
        let first = if coalesced_out.is_empty() {
            match raw_rx.recv() {
                Ok(res) => Some(res),
                Err(_) => break,
            }
        } else {
            match raw_rx.recv_timeout(config.debounce_duration) {
                Ok(res) => Some(res),
                Err(RecvTimeoutError::Timeout) => {
                    if !flush_coalesced_outgoing(&out_tx, &mut coalesced_out) {
                        break;
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };

        if let Some(Ok(ev)) = first {
            record_raw_event(ev, &mut pending, &config);
        }

        // Coalesce burst of events over `config.debounce_duration`.
        let deadline = Instant::now() + config.debounce_duration;
        let mut disconnected = false;
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            match raw_rx.recv_timeout(remaining) {
                Ok(Ok(ev)) => record_raw_event(ev, &mut pending, &config),
                Ok(Err(_)) => continue,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        for (path, op) in pending.drain() {
            let rel_str = normalize_relative_path(&repo_root, &path);

            match op {
                PendingOp::Upsert => {
                    let Ok(meta) = std::fs::metadata(&path) else {
                        continue;
                    };
                    if !meta.is_file() {
                        continue;
                    }

                    // Git's racy-file metadata gate: skip BLAKE3 hashing only when
                    // `(file_size, mtime_nanos)` matches tracked state AND `now - mtime > 1s`.
                    if let Some(&tracked) = tracked_meta.get(&rel_str) {
                        if is_racy_clean(&meta, tracked, now_nanos) {
                            continue;
                        }
                    }

                    if let Ok((_, new_rev)) = ContentHasher::hash_file(&path) {
                        if let Some(sig) = metadata_signature(&meta) {
                            tracked_meta.insert(rel_str.clone(), sig);
                        }

                        let mut guard = known_revisions.write();
                        let prev_rev = guard.get(&rel_str).cloned();

                        if prev_rev.as_ref() == Some(&new_rev) {
                            // Content unchanged (touch/metadata-only event) -> discard
                            continue;
                        }

                        guard.insert(rel_str.clone(), new_rev.clone());
                        drop(guard);

                        let file_type = SourceFileType::classify(&path, None);
                        let discovered = DiscoveredFile {
                            absolute_path: path,
                            relative_path: rel_str,
                            size_bytes: meta.len(),
                            revision: new_rev,
                            file_type,
                        };

                        let out_event = if prev_rev.is_some() {
                            FileEvent::Modified(discovered)
                        } else {
                            FileEvent::Created(discovered)
                        };

                        if !emit_with_backpressure(&out_tx, &mut coalesced_out, out_event) {
                            return;
                        }
                    }
                }
                PendingOp::Remove => {
                    tracked_meta.remove(&rel_str);
                    let removed = known_revisions.write().remove(&rel_str).is_some();
                    if removed
                        && !emit_with_backpressure(
                            &out_tx,
                            &mut coalesced_out,
                            FileEvent::Deleted(rel_str),
                        )
                    {
                        return;
                    }
                }
            }
        }

        if !flush_coalesced_outgoing(&out_tx, &mut coalesced_out) {
            break;
        }
        if disconnected {
            break;
        }
    }
}

/// Determines whether a path matches exclusion patterns or temporary editor files.
fn should_ignore_path(path: &Path, config: &WatcherConfig) -> bool {
    let s = path.to_string_lossy();

    // Editor swap, backup, and lock files
    if s.ends_with('~')
        || s.ends_with(".swp")
        || s.ends_with(".tmp")
        || s.ends_with(".lock")
        || s.contains(".git")
        || s.contains(".agent")
    {
        return true;
    }

    if config.exclude_secrets && SecretDetector::is_secret_path(path) {
        return true;
    }

    for exclusion in &config.custom_exclusions {
        if s.contains(exclusion.as_str()) {
            return true;
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_watcher_lifecycle_and_content_deduplication() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        let initial_file = root.join("lib.rs");
        std::fs::write(&initial_file, "pub fn add() {}").expect("write");

        let initial_discovered = DiscoveredFile {
            absolute_path: initial_file.clone(),
            relative_path: "lib.rs".to_string(),
            size_bytes: 16,
            revision: ContentHasher::hash_file(&initial_file).unwrap().1,
            file_type: SourceFileType::Code(crate::filter::SourceLanguage::Rust),
        };

        let watcher = RepositoryWatcher::new(root, Some(&[initial_discovered])).expect("watcher");

        // Touch without modifying content: hash remains identical
        std::fs::write(&initial_file, "pub fn add() {}").expect("write same");
        std::thread::sleep(Duration::from_millis(150));
        let events = watcher.poll_events();
        assert!(
            events.is_empty(),
            "Spurious touch event was not deduplicated!"
        );

        // Modify content (poll up to 2s so loaded CI runners never flake on OS FS delivery)
        std::fs::write(&initial_file, "pub fn add() { 1 + 1; }").expect("write mod");
        let mod_deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_modified = false;
        while Instant::now() < mod_deadline {
            let events = watcher.poll_events();
            if events
                .iter()
                .any(|e| matches!(e, FileEvent::Modified(f) if f.relative_path == "lib.rs"))
            {
                saw_modified = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            saw_modified,
            "Expected FileEvent::Modified for lib.rs within 2s"
        );

        // Create new file
        let new_file = root.join("utils.rs");
        std::fs::write(&new_file, "pub fn util() {}").expect("write new");
        let create_deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_created = false;
        while Instant::now() < create_deadline {
            let events = watcher.poll_events();
            if events
                .iter()
                .any(|e| matches!(e, FileEvent::Created(f) if f.relative_path == "utils.rs"))
            {
                saw_created = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(
            saw_created,
            "Expected FileEvent::Created for utils.rs within 2s"
        );
    }

    #[test]
    fn test_racy_file_metadata_gate() {
        let dir = tempdir().expect("tempdir");
        let file_path = dir.path().join("racy.rs");
        std::fs::write(&file_path, "fn racy() {}").expect("write");
        let meta = std::fs::metadata(&file_path).expect("metadata");
        let sig = metadata_signature(&meta).expect("sig");

        // Within 1s of mtime -> must NOT skip hashing
        assert!(!is_racy_clean(&meta, sig, sig.1 + 500_000_000));
        // Exactly 1s -> must NOT skip hashing (requires strictly > 1s)
        assert!(!is_racy_clean(&meta, sig, sig.1 + 1_000_000_000));
        // > 1s after mtime and matching (size, mtime_nanos) -> skip hashing
        assert!(is_racy_clean(&meta, sig, sig.1 + 1_500_000_000));
        // Mismatched size -> must NOT skip hashing
        assert!(!is_racy_clean(
            &meta,
            (sig.0 + 1, sig.1),
            sig.1 + 2_000_000_000
        ));
    }

    #[test]
    fn test_coalescing_backpressure() {
        let (tx, rx) = bounded::<FileEvent>(1);
        let mut coalesced = HashMap::new();
        let make_file = |name: &str, rev: &str| DiscoveredFile {
            absolute_path: PathBuf::from(name),
            relative_path: name.to_string(),
            size_bytes: 10,
            revision: RevisionId::new(rev.to_string()),
            file_type: SourceFileType::Unknown,
        };

        // First event fills the capacity-1 channel
        assert!(emit_with_backpressure(
            &tx,
            &mut coalesced,
            FileEvent::Created(make_file("a.rs", "r1"))
        ));
        assert!(coalesced.is_empty());

        // Subsequent events for same path while full coalesce without blocking
        assert!(emit_with_backpressure(
            &tx,
            &mut coalesced,
            FileEvent::Created(make_file("a.rs", "r2"))
        ));
        assert!(emit_with_backpressure(
            &tx,
            &mut coalesced,
            FileEvent::Modified(make_file("a.rs", "r3"))
        ));
        assert_eq!(coalesced.len(), 1);
        assert!(matches!(
            coalesced.get("a.rs"),
            Some(FileEvent::Created(f)) if f.revision.as_str() == "r3"
        ));

        // Drain channel and flush coalesced
        let first = rx.recv().unwrap();
        assert!(matches!(first, FileEvent::Created(f) if f.revision.as_str() == "r1"));
        assert!(flush_coalesced_outgoing(&tx, &mut coalesced));
        assert!(coalesced.is_empty());
        let second = rx.recv().unwrap();
        assert!(matches!(second, FileEvent::Created(f) if f.revision.as_str() == "r3"));
    }
}
