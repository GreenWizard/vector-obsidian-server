//! Repository traits (interfaces) for data access.
//!
//! These traits define the contract for data persistence.
//! Implementations live in `vos-api` (SQLx) or can be mocked for tests.

use async_trait::async_trait;
use crate::{models::*, Result};

/// Project repository trait.
#[async_trait]
pub trait ProjectRepository: Send + Sync {
    async fn create(&self, project: &Project) -> Result<Project>;
    async fn get(&self, id: &str) -> Result<Option<Project>>;
    async fn list(&self) -> Result<Vec<Project>>;
    async fn delete(&self, id: &str) -> Result<bool>;
    async fn update_vault_path(&self, id: &str, vault_path: &str) -> Result<Option<Project>>;
}

/// API Token repository trait.
#[async_trait]
pub trait TokenRepository: Send + Sync {
    async fn create(&self, token: &ApiToken) -> Result<ApiToken>;
    async fn get_by_prefix(&self, prefix: &str) -> Result<Option<ApiToken>>;
    async fn get_by_id(&self, id: &str) -> Result<Option<ApiToken>>;
    async fn list(&self) -> Result<Vec<ApiToken>>;
    async fn delete(&self, id: &str) -> Result<bool>;
    async fn update_last_used(&self, id: &str) -> Result<()>;
}

/// Chunk repository trait.
#[async_trait]
pub trait ChunkRepository: Send + Sync {
    async fn upsert(&self, chunk: &Chunk) -> Result<Chunk>;
    async fn upsert_batch(&self, chunks: &[Chunk]) -> Result<usize>;
    async fn get(&self, id: &str) -> Result<Option<Chunk>>;
    async fn delete_by_source(&self, project_id: &str, source_path: &str) -> Result<usize>;
    async fn delete_by_project(&self, project_id: &str) -> Result<usize>;
    async fn list_by_project(&self, project_id: &str, limit: usize, offset: usize) -> Result<Vec<Chunk>>;
    async fn count_by_project(&self, project_id: &str) -> Result<i64>;
}

/// Chunk link repository trait.
#[async_trait]
pub trait ChunkLinkRepository: Send + Sync {
    async fn upsert(&self, link: &ChunkLink) -> Result<ChunkLink>;
    async fn upsert_batch(&self, links: &[ChunkLink]) -> Result<usize>;
    async fn delete_by_source_chunk(&self, source_chunk_id: &str) -> Result<usize>;
    async fn get_by_source_chunk(&self, source_chunk_id: &str) -> Result<Vec<ChunkLink>>;
    async fn get_by_target_path(&self, project_id: &str, target_path: &str) -> Result<Vec<ChunkLink>>;
    async fn resolve_unresolved(&self, project_id: &str) -> Result<usize>;
}

/// Task repository trait.
#[async_trait]
pub trait TaskRepository: Send + Sync {
    async fn create(&self, task: &Task) -> Result<Task>;
    async fn get(&self, id: &str) -> Result<Option<Task>>;
    async fn update(&self, task: &Task) -> Result<Task>;
    async fn delete(&self, id: &str) -> Result<bool>;
    async fn list(&self, filters: &TaskFilters, limit: usize, offset: usize) -> Result<Vec<Task>>;
    async fn count(&self, filters: &TaskFilters) -> Result<i64>;
    async fn list_by_assignee(&self, assignee_type: AssigneeType, assignee_id: &str, since: Option<chrono::DateTime<chrono::Utc>>, limit: usize) -> Result<Vec<Task>>;
    async fn delete_by_project(&self, project_id: &str) -> Result<usize>;
}

/// Search repository trait (hybrid vector + BM25).
#[async_trait]
pub trait SearchRepository: Send + Sync {
    async fn search(&self, request: &SearchRequest, token_claims: &TokenClaims) -> Result<SearchResponse>;
    async fn get_chunk_with_context(&self, chunk_id: &str, token_claims: &TokenClaims) -> Result<Option<Chunk>>;
}

/// Spec (file) repository trait - filesystem operations.
#[async_trait]
pub trait SpecRepository: Send + Sync {
    async fn create(&self, request: &CreateSpecRequest) -> Result<SpecResponse>;
    async fn update(&self, project_id: &str, path: &str, request: &UpdateSpecRequest) -> Result<SpecResponse>;
    async fn delete(&self, project_id: &str, path: &str) -> Result<bool>;
    async fn get(&self, project_id: &str, path: &str) -> Result<Option<SpecResponse>>;
    async fn list(&self, project_id: &str, prefix: Option<&str>) -> Result<Vec<SpecResponse>>;
}

/// Attachment repository trait - filesystem operations.
#[async_trait]
pub trait AttachmentRepository: Send + Sync {
    async fn upload(&self, project_id: &str, path: &str, content: &[u8], mime_type: Option<&str>) -> Result<AttachmentMeta>;
    async fn download(&self, project_id: &str, path: &str) -> Result<Option<Vec<u8>>>;
    async fn delete(&self, project_id: &str, path: &str) -> Result<bool>;
    async fn get_meta(&self, project_id: &str, path: &str) -> Result<Option<AttachmentMeta>>;
    async fn list(&self, project_id: &str, prefix: Option<&str>) -> Result<Vec<AttachmentMeta>>;
}

/// Health/status repository trait.
#[async_trait]
pub trait StatusRepository: Send + Sync {
    async fn health(&self) -> Result<HealthResponse>;
    async fn status(&self) -> Result<StatusResponse>;
}

/// Combined repository trait for convenience.
#[async_trait]
pub trait RepositoryBundle: Send + Sync {
    fn projects(&self) -> &dyn ProjectRepository;
    fn tokens(&self) -> &dyn TokenRepository;
    fn chunks(&self) -> &dyn ChunkRepository;
    fn chunk_links(&self) -> &dyn ChunkLinkRepository;
    fn tasks(&self) -> &dyn TaskRepository;
    fn search(&self) -> &dyn SearchRepository;
    fn specs(&self) -> &dyn SpecRepository;
    fn attachments(&self) -> &dyn AttachmentRepository;
    fn status(&self) -> &dyn StatusRepository;
}