//! File system watcher: debounces `notify` events for all project folders and turns them into
//! ingestion jobs. Changes inside `.obsidian/`, other hidden folders, `attachments/` and
//! non-`.md` files (e.g. `.canvas`) are ignored.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::{debug, info, warn};
use vos_core::{Error, Result};

use crate::markdown;
use crate::queue::{IngestJob, IngestQueue};

struct Roots {
    /// canonical project root → project id
    by_root: HashMap<PathBuf, String>,
}

impl Roots {
    /// Map an absolute path to `(project_id, root, relative path)` (longest root wins).
    fn locate(&self, path: &Path) -> Option<(String, PathBuf, PathBuf)> {
        self.by_root
            .iter()
            .filter_map(|(root, id)| path.strip_prefix(root).ok().map(|rel| (root, id, rel)))
            .max_by_key(|(root, _, _)| root.as_os_str().len())
            .map(|(root, id, rel)| (id.clone(), root.clone(), rel.to_path_buf()))
    }
}

/// Watches every project's vault folder and feeds the [`IngestQueue`].
#[derive(Clone)]
pub struct WatchManager {
    watcher: Arc<Mutex<RecommendedWatcher>>,
    roots: Arc<Mutex<Roots>>,
}

impl WatchManager {
    /// Create the watcher and spawn the debounce loop on the current Tokio runtime.
    pub fn start(queue: IngestQueue, debounce_ms: u64) -> Result<Self> {
        let (tx, rx) = mpsc::unbounded_channel::<notify::Result<Event>>();
        let watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        })
        .map_err(|e| Error::Ingestion(format!("failed to create file watcher: {e}")))?;
        let roots = Arc::new(Mutex::new(Roots { by_root: HashMap::new() }));
        tokio::spawn(debounce_loop(rx, roots.clone(), queue, Duration::from_millis(debounce_ms.max(10))));
        Ok(Self { watcher: Arc::new(Mutex::new(watcher)), roots })
    }

    /// Start watching a project folder (created if missing).
    pub fn add_project(&self, project_id: &str, root: &Path) -> Result<()> {
        std::fs::create_dir_all(root)?;
        let canonical = root.canonicalize()?;
        let mut roots = self.roots.lock().expect("watch roots poisoned");
        if roots.by_root.get(&canonical).is_some_and(|id| id == project_id) {
            return Ok(());
        }
        self.watcher
            .lock()
            .expect("watcher poisoned")
            .watch(&canonical, RecursiveMode::Recursive)
            .map_err(|e| Error::Ingestion(format!("failed to watch {}: {e}", canonical.display())))?;
        roots.by_root.insert(canonical.clone(), project_id.to_string());
        info!(project_id, root = %canonical.display(), "watching project folder");
        Ok(())
    }

    /// Stop watching a project folder.
    pub fn remove_project(&self, project_id: &str) {
        let mut roots = self.roots.lock().expect("watch roots poisoned");
        let removed: Vec<PathBuf> =
            roots.by_root.iter().filter(|(_, id)| *id == project_id).map(|(r, _)| r.clone()).collect();
        for root in removed {
            roots.by_root.remove(&root);
            if let Err(e) = self.watcher.lock().expect("watcher poisoned").unwatch(&root) {
                debug!(root = %root.display(), error = %e, "unwatch failed");
            }
        }
    }

    /// Number of watched project folders.
    pub fn watched(&self) -> usize {
        self.roots.lock().expect("watch roots poisoned").by_root.len()
    }
}

async fn debounce_loop(
    mut rx: mpsc::UnboundedReceiver<notify::Result<Event>>,
    roots: Arc<Mutex<Roots>>,
    queue: IngestQueue,
    debounce: Duration,
) {
    let mut pending: HashMap<PathBuf, Instant> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100).min(debounce));
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(Ok(event)) => {
                    if matches!(event.kind, EventKind::Access(_)) {
                        continue;
                    }
                    for path in event.paths {
                        pending.insert(path, Instant::now());
                    }
                }
                Some(Err(e)) => warn!(error = %e, "watch error"),
                None => break,
            },
            _ = tick.tick() => {
                let now = Instant::now();
                let ready: Vec<PathBuf> = pending
                    .iter()
                    .filter(|(_, t)| now.duration_since(**t) >= debounce)
                    .map(|(p, _)| p.clone())
                    .collect();
                for path in ready {
                    pending.remove(&path);
                    let located = roots.lock().expect("watch roots poisoned").locate(&path);
                    if let Some((project_id, root, rel)) = located {
                        if let Some(job) = job_for(&project_id, &root, &rel, &path) {
                            debug!(?job, "file change");
                            queue.enqueue(job);
                        }
                    }
                }
            }
        }
    }
}

/// Decide what a settled change at `full` means. The event kind is not trusted (editors
/// save via rename, events coalesce); the current state of the file system is.
fn job_for(project_id: &str, root: &Path, rel: &Path, full: &Path) -> Option<IngestJob> {
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if rel_str.is_empty() {
        return None;
    }
    if full.is_dir() {
        // A folder appeared (e.g. moved into the vault): rescan the project.
        return markdown::is_watchable_dir(rel)
            .then(|| IngestJob::Project { project_id: project_id.into(), root: root.to_path_buf() });
    }
    if full.exists() {
        return markdown::is_indexable(rel)
            .then(|| IngestJob::File { project_id: project_id.into(), root: root.to_path_buf(), path: rel_str });
    }
    // Gone: a note or a whole folder of notes. Removal covers both (and is a no-op otherwise).
    markdown::is_watchable_dir(rel).then(|| IngestJob::Remove { project_id: project_id.into(), path: rel_str })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_changes_to_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/a.md"), "x").unwrap();

        let job = job_for("p", root, Path::new("notes/a.md"), &root.join("notes/a.md"));
        assert!(matches!(job, Some(IngestJob::File { ref path, .. }) if path == "notes/a.md"));

        let job = job_for("p", root, Path::new("notes/gone.md"), &root.join("notes/gone.md"));
        assert!(matches!(job, Some(IngestJob::Remove { ref path, .. }) if path == "notes/gone.md"));

        let job = job_for("p", root, Path::new("notes"), &root.join("notes"));
        assert!(matches!(job, Some(IngestJob::Project { .. })));

        // a vanished folder, even one whose name looks like a file
        let job = job_for("p", root, Path::new("v1.2"), &root.join("v1.2"));
        assert!(matches!(job, Some(IngestJob::Remove { ref path, .. }) if path == "v1.2"));

        assert!(job_for("p", root, Path::new(".obsidian/workspace.json"), &root.join(".obsidian/workspace.json")).is_none());
        std::fs::create_dir_all(root.join("canvas")).unwrap();
        std::fs::write(root.join("canvas/b.canvas"), "{}").unwrap();
        assert!(job_for("p", root, Path::new("canvas/b.canvas"), &root.join("canvas/b.canvas")).is_none());
        assert!(job_for("p", root, Path::new("attachments/x.png"), &root.join("attachments/x.png")).is_none());
    }

    #[test]
    fn longest_root_wins() {
        let roots = Roots {
            by_root: HashMap::from([
                (PathBuf::from("/vault"), "outer".to_string()),
                (PathBuf::from("/vault/inner"), "inner".to_string()),
            ]),
        };
        let (id, _, rel) = roots.locate(Path::new("/vault/inner/a.md")).unwrap();
        assert_eq!((id.as_str(), rel.as_path()), ("inner", Path::new("a.md")));
        assert!(roots.locate(Path::new("/elsewhere/a.md")).is_none());
    }
}
