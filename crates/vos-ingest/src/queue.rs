//! Serial ingestion queue: one background worker applies every index write in order, so the
//! watcher, the API and startup re-indexing never write the same source concurrently.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::{mpsc, oneshot};
use tracing::warn;
use vos_core::{Error, Result};

use crate::pipeline::{FileOutcome, IngestionPipeline};

/// A unit of ingestion work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngestJob {
    /// (Re-)index one vault-relative file; a missing file removes its chunks.
    File { project_id: String, root: PathBuf, path: String },
    /// Remove the chunks of a source file, or of every source below a folder.
    Remove { project_id: String, path: String },
    /// Full re-index of a project (unchanged files are skipped by hash).
    Project { project_id: String, root: PathBuf },
}

type Reply = oneshot::Sender<Result<usize>>;

enum Message {
    Job(IngestJob, Option<Reply>),
    Flush(oneshot::Sender<()>),
}

/// Handle to the ingestion worker. Cheap to clone.
#[derive(Clone)]
pub struct IngestQueue {
    tx: mpsc::UnboundedSender<Message>,
    depth: Arc<AtomicUsize>,
}

impl IngestQueue {
    /// Spawn the worker on the current Tokio runtime.
    pub fn start(pipeline: Arc<IngestionPipeline>) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        let depth = Arc::new(AtomicUsize::new(0));
        let worker_depth = depth.clone();
        tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    Message::Job(job, reply) => {
                        let result = run_job(&pipeline, &job).await;
                        worker_depth.fetch_sub(1, Ordering::SeqCst);
                        match reply {
                            Some(reply) => {
                                let _ = reply.send(result);
                            }
                            None => {
                                if let Err(e) = result {
                                    warn!(?job, error = %e, "ingest job failed");
                                }
                            }
                        }
                    }
                    Message::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        Self { tx, depth }
    }

    /// Queue a job without waiting for it.
    pub fn enqueue(&self, job: IngestJob) {
        self.send(job, None);
    }

    /// Queue a job and wait for its result: chunks written (`File`, `Project`) or removed (`Remove`).
    pub async fn run(&self, job: IngestJob) -> Result<usize> {
        let (reply, result) = oneshot::channel();
        self.send(job, Some(reply));
        result.await.map_err(|_| Error::Internal("ingest worker has stopped".into()))?
    }

    fn send(&self, job: IngestJob, reply: Option<Reply>) {
        self.depth.fetch_add(1, Ordering::SeqCst);
        if self.tx.send(Message::Job(job, reply)).is_err() {
            self.depth.fetch_sub(1, Ordering::SeqCst);
            warn!("ingest worker has stopped; job dropped");
        }
    }

    /// Jobs queued or in progress.
    pub fn depth(&self) -> usize {
        self.depth.load(Ordering::SeqCst)
    }

    /// Wait until every job queued before this call has finished.
    pub async fn flush(&self) {
        let (done_tx, done_rx) = oneshot::channel();
        if self.tx.send(Message::Flush(done_tx)).is_ok() {
            let _ = done_rx.await;
        }
    }
}

async fn run_job(pipeline: &IngestionPipeline, job: &IngestJob) -> Result<usize> {
    match job {
        IngestJob::File { project_id, root, path } => Ok(match pipeline.ingest_file(project_id, root, path).await? {
            FileOutcome::Indexed(n) | FileOutcome::Removed(n) => n,
            FileOutcome::Unchanged => 0,
        }),
        IngestJob::Remove { project_id, path } => pipeline.delete_path(project_id, path).await,
        IngestJob::Project { project_id, root } => Ok(pipeline.ingest_project(project_id, root).await?.chunks),
    }
}
