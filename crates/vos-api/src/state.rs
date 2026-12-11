//! Application state.

use std::sync::Arc;
use vos_core::{Config, Result};
use vos_core::services::*;
use vos_core::repositories::*;
use crate::repositories::*;
use std::path::PathBuf;
use crate::services::*;
use sqlx::SqlitePool;
use vos_ingest::{IngestionPipeline, Chunker, OrtEmbedder, WikilinkExtractor};

/// Application state shared across all handlers.
pub struct AppState {
    config: Config,
    pool: SqlitePool,
    vault_root: PathBuf,
    
    // Services
    project_service: ProjectServiceImpl,
    token_service: TokenServiceImpl,
    ingestion_service: IngestionServiceImpl,
    search_service: SearchServiceImpl,
    task_service: TaskServiceImpl,
    spec_service: SpecServiceImpl,
    attachment_service: AttachmentServiceImpl,
    status_service: StatusServiceImpl,
    
    // Ingestion pipeline
    pipeline: Option<Arc<IngestionPipeline>>,
}

impl AppState {
    /// Create new application state from config.
    pub async fn new(config: Config) -> Result<Self> {
        // Ensure data directory exists
        if let Some(parent) = config.database.path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Connect to database
        let pool = SqlitePool::connect(&format!("sqlite://{}", config.database.path.display())).await?;

        // Run migrations
        sqlx::migrate!("../../migrations").run(&pool).await?;

        // Initialize services
        let project_service = ProjectServiceImpl::new(pool.clone());
        let token_service = TokenServiceImpl::new(pool.clone());
        let search_service = SearchServiceImpl::new(pool.clone());
        let task_service = TaskServiceImpl::new(pool.clone());
        let spec_service = SpecServiceImpl::new(pool.clone(), config.vault.root.clone());
        let attachment_service = AttachmentServiceImpl::new(pool.clone(), config.vault.root.clone());
        let status_service = StatusServiceImpl::new(pool.clone());

        // Ingestion pipeline (initialized later when embedder is ready)
        let ingestion_service = IngestionServiceImpl::new(
            vos_ingest::pipeline::IngestionPipeline::new(
                pool.clone(),
                Chunker::default(),
                OrtEmbedder::new(
                    &config.embeddings.model_path,
                    &config.embeddings.tokenizer_path,
                )?,
                WikilinkExtractor::new()?,
                vos_ingest::PipelineConfig {
                    chunk_target_tokens: config.ingest.chunk_target_tokens,
                    chunk_overlap_tokens: config.ingest.chunk_overlap_tokens,
                },
            )
        );

        Ok(Self {
            config,
            pool,
            vault_root: config.vault.root.clone(),
            project_service,
            token_service,
            ingestion_service,
            search_service,
            task_service,
            spec_service,
            attachment_service,
            status_service,
            pipeline: None,
        })
    }

    /// Initialize ingestion pipeline (called after embedder is ready).
    pub fn init_pipeline(&mut self) -> Result<()> {
        let pipeline = Arc::new(vos_ingest::pipeline::IngestionPipeline::new(
            self.pool.clone(),
            Chunker::new(vos_ingest::ChunkerConfig {
                target_tokens: self.config.ingest.chunk_target_tokens,
                overlap_tokens: self.config.ingest.chunk_overlap_tokens,
            }),
            OrtEmbedder::new(
                &self.config.embeddings.model_path,
                &self.config.embeddings.tokenizer_path,
            )?,
            WikilinkExtractor::new()?,
            vos_ingest::PipelineConfig {
                chunk_target_tokens: self.config.ingest.chunk_target_tokens,
                chunk_overlap_tokens: self.config.ingest.chunk_overlap_tokens,
            },
        ));
        self.pipeline = Some(pipeline.clone());
        self.ingestion_service = IngestionServiceImpl::new((*pipeline).clone());
        Ok(())
    }

    // Service accessors
    pub fn projects(&self) -> &dyn ProjectService { &self.project_service }
    pub fn tokens(&self) -> &dyn TokenService { &self.token_service }
    pub fn ingestion(&self) -> &dyn IngestionService { &self.ingestion_service }
    pub fn search(&self) -> &dyn SearchService { &self.search_service }
    pub fn tasks(&self) -> &dyn TaskService { &self.task_service }
    pub fn specs(&self) -> &dyn SpecService { &self.spec_service }
    pub fn attachments(&self) -> &dyn AttachmentService { &self.attachment_service }
    pub fn status(&self) -> &dyn StatusService { &self.status_service }

    pub fn config(&self) -> &Config { &self.config }
    pub fn pool(&self) -> &SqlitePool { &self.pool }
    pub fn vault_root(&self) -> &PathBuf { &self.vault_root }
}

impl Clone for AppState {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            pool: self.pool.clone(),
            vault_root: self.vault_root.clone(),
            project_service: ProjectServiceImpl::new(self.pool.clone()),
            token_service: TokenServiceImpl::new(self.pool.clone()),
            ingestion_service: self.ingestion_service.clone(),
            search_service: SearchServiceImpl::new(self.pool.clone()),
            task_service: TaskServiceImpl::new(self.pool.clone()),
            spec_service: SpecServiceImpl::new(self.pool.clone(), self.vault_root.clone()),
            attachment_service: AttachmentServiceImpl::new(self.pool.clone(), self.vault_root.clone()),
            status_service: StatusServiceImpl::new(self.pool.clone()),
            pipeline: self.pipeline.clone(),
        }
    }
}