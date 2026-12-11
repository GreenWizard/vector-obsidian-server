//! File system watcher for automatic ingestion.

use crate::IngestionPipeline;
use vos_core::{Result, Error};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tracing::{info, warn, debug, error};

/// File watcher for automatic ingestion.
pub struct FileWatcher {
    watcher: RecommendedWatcher,
    rx: mpsc::Receiver<notify::Result<Event>>,
    debounce_ms: u64,
    pending: HashMap<PathBuf, tokio::time::Instant>,
}

impl FileWatcher {
    /// Create a new file watcher.
    pub fn new(debounce_ms: u64) -> Result<Self> {
        let (tx, rx) = mpsc::channel(1000);

        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Err(e) = tx.blocking_send(res) {
                error!("Failed to send watch event: {}", e);
            }
        })?;

        Ok(Self {
            watcher,
            rx,
            debounce_ms,
            pending: HashMap::new(),
        })
    }

    /// Watch a directory for Markdown file changes.
    pub fn watch(&mut self, path: &Path) -> Result<()> {
        self.watcher.watch(path, RecursiveMode::Recursive)
            .map_err(|e| Error::Ingestion(format!("Failed to watch path: {e}")))?;
        info!("Watching directory: {}", path.display());
        Ok(())
    }

    /// Run the watcher loop, calling the handler for each debounced event.
    pub async fn run<F, Fut>(mut self, mut handler: F) -> Result<()>
    where
        F: FnMut(&Event) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<()>> + Send,
    {
        let mut interval = tokio::time::interval(Duration::from_millis(100));

        loop {
            tokio::select! {
                _ = interval.tick() => {
                    // Process debounced events
                    let now = tokio::time::Instant::now();
                    let debounce_duration = Duration::from_millis(self.debounce_ms);

                    // Collect events that are ready to process
                    let mut to_process = Vec::new();
                    self.pending.retain(|path, timestamp| {
                        if now.duration_since(*timestamp) >= debounce_duration {
                            to_process.push(path.clone());
                            false
                        } else {
                            true
                        }
                    });

                    for path in to_process {
                        // Create a synthetic event for the debounced path
                        let event = Event {
                            kind: EventKind::Modify(notify::event::ModifyKind::Data(notify::event::DataChange::Content)),
                            paths: vec![path.clone()],
                            attrs: Default::default(),
                        };
                        if let Err(e) = handler(&event).await {
                            warn!("Handler error for {}: {}", path.display(), e);
                        }
                    }
                }
                event_result = self.rx.recv() => {
                    match event_result {
                        Some(Ok(event)) => {
                            if self.should_process(&event) {
                                self.handle_event(event.clone());
                            }
                        }
                        Some(Err(e)) => {
                            warn!("Watch error: {}", e);
                        }
                        None => {
                            info!("Watch channel closed");
                            break;
                        }
                    }
                }
            }
        }

        Ok(())
    }

    /// Check if we should process this event (only .md files).
    fn should_process(&self, event: &Event) -> bool {
        event.paths.iter().any(|path| {
            path.extension().map(|e| e == "md").unwrap_or(false)
        })
    }

    /// Handle a file system event with debouncing.
    fn handle_event(&mut self, event: Event) {
        for path in event.paths {
            let now = tokio::time::Instant::now();
            self.pending.insert(path, now);
        }
    }
}

/// Create a watcher for a project.
pub async fn create_project_watcher(
    project_id: String,
    vault_path: PathBuf,
    pipeline: Arc<IngestionPipeline>,
    debounce_ms: u64,
) -> Result<()> {
    let mut watcher = FileWatcher::new(debounce_ms)?;
    watcher.watch(&vault_path)?;

    let handler = move |event: &Event| {
        let project_id = project_id.clone();
        let pipeline = pipeline.clone();
        let vault_path = vault_path.clone();
        // Clone event data to avoid lifetime issues
        let paths: Vec<_> = event.paths.clone();
        let kind = event.kind.clone();
        
        async move {
            for path in &paths {
                if let Ok(relative) = path.strip_prefix(&vault_path) {
                    let relative_str = relative.to_string_lossy().to_string();
                    
                    match &kind {
                        EventKind::Create(_) | EventKind::Modify(_) => {
                            debug!("File changed: {}", relative_str);
                            if let Err(e) = pipeline.ingest_file(&project_id, &vault_path, &relative_str).await {
                                warn!("Failed to ingest {}: {}", relative_str, e);
                            }
                        }
                        EventKind::Remove(_) => {
                            debug!("File removed: {}", relative_str);
                            if let Err(e) = pipeline.delete_source(&project_id, &relative_str).await {
                                warn!("Failed to delete source {}: {}", relative_str, e);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        }
    };

    watcher.run(handler).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn test_watcher_creation() {
        let watcher = FileWatcher::new(500);
        assert!(watcher.is_ok());
    }
}