//! Service traits (business logic interfaces).
//!
//! These traits define the high-level operations that compose repository calls.
//! Implementations live in `vos-api` (or `vos-ingest` for ingestion service).

use async_trait::async_trait;
use crate::{models::*, repositories::*, Result};

/// Project service trait.
#[async_trait]
pub trait ProjectService: Send + Sync {
    async fn create_project(&self, request: CreateProjectRequest) -> Result<Project>;
    async fn get_project(&self, id: &str) -> Result<Option<Project>>;
    async fn list_projects(&self) -> Result<Vec<Project>>;
    async fn delete_project(&self, id: &str) -> Result<bool>;
}

/// Token service trait.
#[async_trait]
pub trait TokenService: Send + Sync {
    /// Create a new token (CLI only - returns plaintext token once).
    async fn create_token(&self, request: CreateTokenRequest) -> Result<(ApiToken, String)>;
    async fn list_tokens(&self) -> Result<Vec<TokenResponse>>;
    async fn revoke_token(&self, id: &str) -> Result<bool>;
    async fn validate_token(&self, plaintext: &str) -> Result<Option<TokenClaims>>;
}

/// Ingestion service trait.
#[async_trait]
pub trait IngestionService: Send + Sync {
    /// Ingest a single file (called by watcher or API).
    async fn ingest_file(&self, project_id: &str, path: &str) -> Result<usize>;
    /// Ingest all files in a project (full re-index).
    async fn ingest_project(&self, project_id: &str) -> Result<usize>;
    /// Delete chunks for a source file.
    async fn delete_source(&self, project_id: &str, path: &str) -> Result<usize>;
    /// Get ingestion queue depth.
    async fn queue_depth(&self) -> Result<usize>;
}

/// Search service trait.
#[async_trait]
pub trait SearchService: Send + Sync {
    async fn search(&self, request: SearchRequest, claims: &TokenClaims) -> Result<SearchResponse>;
    async fn get_chunk(&self, chunk_id: &str, claims: &TokenClaims) -> Result<Option<Chunk>>;
}

/// Task service trait.
#[async_trait]
pub trait TaskService: Send + Sync {
    async fn create_task(&self, request: CreateTaskRequest) -> Result<Task>;
    async fn get_task(&self, id: &str) -> Result<Option<Task>>;
    async fn update_task(&self, id: &str, request: UpdateTaskRequest) -> Result<Task>;
    async fn delete_task(&self, id: &str) -> Result<bool>;
    async fn list_tasks(&self, filters: TaskFilters, limit: usize, offset: usize) -> Result<Vec<Task>>;
    async fn poll_tasks(&self, assignee_type: AssigneeType, assignee_id: &str, since: Option<chrono::DateTime<chrono::Utc>>, limit: usize) -> Result<Vec<Task>>;
}

/// Spec service trait (Markdown file operations).
#[async_trait]
pub trait SpecService: Send + Sync {
    async fn create_spec(&self, request: CreateSpecRequest) -> Result<SpecResponse>;
    async fn update_spec(&self, project_id: &str, path: &str, request: UpdateSpecRequest) -> Result<SpecResponse>;
    async fn delete_spec(&self, project_id: &str, path: &str) -> Result<bool>;
    async fn get_spec(&self, project_id: &str, path: &str) -> Result<Option<SpecResponse>>;
    async fn list_specs(&self, project_id: &str, prefix: Option<&str>) -> Result<Vec<SpecResponse>>;
}

/// Attachment service trait (binary file operations).
#[async_trait]
pub trait AttachmentService: Send + Sync {
    async fn upload_attachment(&self, project_id: &str, path: &str, content: &[u8], mime_type: Option<&str>) -> Result<AttachmentMeta>;
    async fn download_attachment(&self, project_id: &str, path: &str) -> Result<Option<Vec<u8>>>;
    async fn delete_attachment(&self, project_id: &str, path: &str) -> Result<bool>;
    async fn get_attachment_meta(&self, project_id: &str, path: &str) -> Result<Option<AttachmentMeta>>;
    async fn list_attachments(&self, project_id: &str, prefix: Option<&str>) -> Result<Vec<AttachmentMeta>>;
}

/// Status service trait.
#[async_trait]
pub trait StatusService: Send + Sync {
    async fn health(&self) -> Result<HealthResponse>;
    async fn status(&self) -> Result<StatusResponse>;
}

/// Combined service bundle for dependency injection.
pub trait ServiceBundle: Send + Sync {
    fn projects(&self) -> &dyn ProjectService;
    fn tokens(&self) -> &dyn TokenService;
    fn ingestion(&self) -> &dyn IngestionService;
    fn search(&self) -> &dyn SearchService;
    fn tasks(&self) -> &dyn TaskService;
    fn specs(&self) -> &dyn SpecService;
    fn attachments(&self) -> &dyn AttachmentService;
    fn status(&self) -> &dyn StatusService;
}