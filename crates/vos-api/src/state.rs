//! Application state shared by all handlers.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::SqlitePool;
use tracing::{info, warn};
use vos_core::{Config, EMBEDDING_DIM, Error, Project, Result, StatusResponse};
use vos_ingest::{EmbeddingService, IngestJob, IngestQueue, IngestionPipeline, WatchManager};

use crate::projects::Projects;
use crate::search::Search;
use crate::tasks::Tasks;
use crate::tokens::Tokens;

/// How often the server re-reads the project list, to follow projects created or deleted by the CLI.
const PROJECT_SYNC_INTERVAL: Duration = Duration::from_secs(10);

pub struct AppState {
    pub config: Config,
    pub pool: SqlitePool,
    /// Every index write goes through this serial queue.
    pub queue: IngestQueue,
    pub projects: Projects,
    pub tokens: Tokens,
    pub tasks: Tasks,
    pub search: Search,
    /// `None` when file watching is disabled (tests).
    watcher: Option<WatchManager>,
    /// Projects being watched and indexed.
    active: Mutex<HashSet<String>>,
    started_at: Instant,
}

impl AppState {
    /// Production setup: open the (already migrated) database, load the embedding model, start
    /// the ingest worker and the file watcher.
    pub async fn new(config: Config) -> Result<Self> {
        let pool = crate::db::connect(&config.database.path).await?;
        crate::db::ensure_migrated(&pool).await?;
        let embeddings = config.embeddings.clone();
        let embedder = tokio::task::spawn_blocking(move || vos_ingest::build_embedder(&embeddings))
            .await
            .map_err(|e| Error::Internal(format!("embedder init panicked: {e}")))??;
        Self::from_parts(config, pool, embedder, true)
    }

    /// Assemble state from an open, migrated pool and an embedder (inside a Tokio runtime).
    pub fn from_parts(config: Config, pool: SqlitePool, embedder: Arc<dyn EmbeddingService>, watch: bool) -> Result<Self> {
        if embedder.dimension() != EMBEDDING_DIM {
            return Err(Error::Validation(format!(
                "the schema stores {EMBEDDING_DIM}-dim vectors but the embedder produces {}",
                embedder.dimension()
            )));
        }
        let pipeline = Arc::new(IngestionPipeline::new(pool.clone(), embedder.clone(), &config.ingest));
        let queue = IngestQueue::start(pipeline);
        let watcher = if watch { Some(WatchManager::start(queue.clone(), config.ingest.debounce_ms)?) } else { None };
        Ok(Self {
            projects: Projects::new(pool.clone(), config.vault.root.clone()),
            tokens: Tokens::new(pool.clone(), &config.auth)?,
            tasks: Tasks::new(pool.clone()),
            search: Search::new(pool.clone(), embedder),
            config,
            pool,
            queue,
            watcher,
            active: Mutex::default(),
            started_at: Instant::now(),
        })
    }

    /// Watch and index every project, then keep following the project list.
    pub async fn start_background(self: &Arc<Self>) -> Result<()> {
        self.sync_projects().await?;
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(PROJECT_SYNC_INTERVAL);
            tick.tick().await;
            loop {
                tick.tick().await;
                let Some(state) = weak.upgrade() else { break };
                if let Err(e) = state.sync_projects().await {
                    warn!(error = %e, "project sync failed");
                }
            }
        });
        Ok(())
    }

    /// Activate projects that appeared in the database and deactivate deleted ones.
    pub async fn sync_projects(&self) -> Result<()> {
        let projects = self.projects.list().await?;
        let current: HashSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
        let gone: Vec<String> =
            self.active.lock().expect("poisoned").iter().filter(|id| !current.contains(id.as_str())).cloned().collect();
        for id in gone {
            self.deactivate_project(&id);
        }
        for project in &projects {
            self.activate_project(project);
        }
        Ok(())
    }

    /// Start watching a project and queue its full index (no-op if already active).
    pub fn activate_project(&self, project: &Project) {
        if !self.active.lock().expect("poisoned").insert(project.id.clone()) {
            return;
        }
        let root = PathBuf::from(&project.vault_path);
        if let Some(watcher) = &self.watcher {
            if let Err(e) = watcher.add_project(&project.id, &root) {
                warn!(project = %project.name, error = %e, "cannot watch project folder");
            }
        }
        self.queue.enqueue(IngestJob::Project { project_id: project.id.clone(), root });
        info!(project = %project.name, project_id = %project.id, "project activated");
    }

    pub fn deactivate_project(&self, project_id: &str) {
        self.active.lock().expect("poisoned").remove(project_id);
        if let Some(watcher) = &self.watcher {
            watcher.remove_project(project_id);
        }
    }

    /// Resolve a project by id or name and record its id on the request's log span.
    pub async fn project(&self, id_or_name: &str) -> Result<Project> {
        let project = self.projects.get(id_or_name).await?;
        tracing::Span::current().record("project_id", project.id.as_str());
        Ok(project)
    }

    pub async fn status(&self) -> Result<StatusResponse> {
        let (total_projects, total_chunks, total_tasks): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM projects), (SELECT COUNT(*) FROM chunks), (SELECT COUNT(*) FROM tasks)",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(StatusResponse {
            version: env!("CARGO_PKG_VERSION").to_string(),
            uptime_seconds: self.started_at.elapsed().as_secs(),
            total_projects,
            total_chunks,
            total_tasks,
            queue_depth: self.queue.depth(),
            db_size_bytes: crate::db::size_bytes(&self.pool).await?,
        })
    }
}
