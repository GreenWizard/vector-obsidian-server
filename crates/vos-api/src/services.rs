//! Service implementations.

use crate::repositories::*;
use std::path::PathBuf;
use crate::state::AppState;
use vos_core::models::*;
use vos_core::services::*;
use vos_core::auth::*;
use vos_core::{Error, Result};
use sqlx::SqlitePool;
use async_trait::async_trait;
use ulid::Ulid;
use chrono::Utc;
use argon2::{Algorithm, Version, Params, PasswordHasher, PasswordVerifier};
use rand::{Rng, RngCore};
use base64::{Engine as _, engine::general_purpose};

/// Project service implementation.
pub struct ProjectServiceImpl {
    repo: SqlxProjectRepository,
}

impl ProjectServiceImpl {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: SqlxProjectRepository::new(pool),
        }
    }
}

#[async_trait]
impl ProjectService for ProjectServiceImpl {
    async fn create_project(&self, request: CreateProjectRequest) -> Result<Project> {
        let now = Utc::now();
        let project = Project {
            id: Ulid::generate().to_string(),
            name: request.name,
            description: request.description,
            vault_path: request.vault_path,
            created_at: now,
            updated_at: now,
        };
        self.repo.create(&project).await
    }

    async fn get_project(&self, id: &str) -> Result<Option<Project>> {
        self.repo.get(id).await
    }

    async fn list_projects(&self) -> Result<Vec<Project>> {
        self.repo.list().await
    }

    async fn delete_project(&self, id: &str) -> Result<bool> {
        self.repo.delete(id).await
    }
}

/// Token service implementation.
pub struct TokenServiceImpl {
    repo: SqlxTokenRepository,
    hasher: Argon2idHasher,
    generator: TokenGeneratorImpl,
}

impl TokenServiceImpl {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: SqlxTokenRepository::new(pool),
            hasher: Argon2idHasher::new(),
            generator: TokenGeneratorImpl::new(),
        }
    }
}

#[async_trait]
impl TokenService for TokenServiceImpl {
    async fn create_token(&self, request: CreateTokenRequest) -> Result<(ApiToken, String)> {
        let (plaintext, hash) = self.generator.generate("vos");
        let token_id = Ulid::generate().to_string();
        let prefix = plaintext.split('_').next().unwrap_or("vos").to_string() + "_";

        let expires_at = request.ttl_days.map(|days| Utc::now() + chrono::Duration::days(days as i64));

        let token = ApiToken {
            id: token_id,
            token_hash: hash,
            token_prefix: prefix,
            name: Some(request.name),
            scopes: serde_json::to_string(&request.scopes)?,
            project_ids: request.project_ids.map(|ids| serde_json::to_string(&ids)).transpose()?,
            expires_at,
            created_at: Utc::now(),
            last_used_at: None,
        };

        self.repo.create(&token).await?;
        Ok((token, plaintext))
    }

    async fn list_tokens(&self) -> Result<Vec<TokenResponse>> {
        let tokens = self.repo.list().await?;
        Ok(tokens.into_iter().map(|t| TokenResponse {
            id: t.id,
            token_prefix: t.token_prefix,
            name: t.name,
            scopes: serde_json::from_str(&t.scopes).unwrap_or_default(),
            project_ids: t.project_ids.and_then(|s| serde_json::from_str(&s).ok()),
            expires_at: t.expires_at,
            created_at: t.created_at,
            last_used_at: t.last_used_at,
        }).collect())
    }

    async fn revoke_token(&self, id: &str) -> Result<bool> {
        self.repo.delete(id).await
    }

    async fn validate_token(&self, plaintext: &str) -> Result<Option<TokenClaims>> {
        // Extract prefix (first 8 chars: "vos_xxxx")
        let prefix = plaintext.split('_').take(2).collect::<Vec<_>>().join("_");
        
        let token = self.repo.get_by_prefix(&prefix).await?;
        let token = match token {
            Some(t) => t,
            None => return Ok(None),
        };

        // Check expiry
        if let Some(expires) = token.expires_at {
            if expires < Utc::now() {
                return Ok(None);
            }
        }

        // Verify hash
        if !self.hasher.verify(plaintext, &token.token_hash)? {
            return Ok(None);
        }

        // Update last used
        self.repo.update_last_used(&token.id).await?;

        let scopes: Vec<Scope> = serde_json::from_str(&token.scopes).unwrap_or_default();
        let project_ids: Option<Vec<String>> = token.project_ids.and_then(|s| serde_json::from_str(&s).ok());

        Ok(Some(TokenClaims {
            token_id: token.id,
            scopes,
            project_ids,
        }))
    }
}

/// Argon2id hasher implementation.
pub struct Argon2idHasher;

impl Argon2idHasher {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl TokenHasher for Argon2idHasher {
    fn hash(&self, plaintext: &str) -> Result<String> {
        let params = Params::new(65536, 3, 4, Some(32)).unwrap();
        let hasher = argon2::Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let salt: [u8; 16] = rand::thread_rng().next_u64().to_le_bytes();
        let salt_string = argon2::password_hash::SaltString::encode_b64(&salt).unwrap();
        
        let hash = hasher.hash_password(plaintext.as_bytes(), &salt_string)
            .map_err(|e| Error::Internal(format!("Argon2 hash failed: {e}")))?
            .to_string();
        Ok(hash)
    }

    fn verify(&self, plaintext: &str, hash: &str) -> Result<bool> {
        let params = Params::new(65536, 3, 4, Some(32)).unwrap();
        let hasher = argon2::Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let parsed_hash = argon2::password_hash::PasswordHash::new(hash).unwrap();
        Ok(hasher.verify_password(plaintext.as_bytes(), &parsed_hash).is_ok())
    }
}

/// Token generator implementation.
pub struct TokenGeneratorImpl;

impl TokenGeneratorImpl {
    pub fn new() -> Self {
        Self
    }
}

impl TokenGenerator for TokenGeneratorImpl {
    fn generate(&self, prefix: &str) -> (String, String) {
        let mut rng = rand::thread_rng();
        let random_part: String = (0..32)
            .map(|_| rng.sample(rand::distributions::Alphanumeric) as char)
            .collect();
        let plaintext = format!("{}_{}", prefix, random_part);
        
        // Hash using argon2id (same as Argon2idHasher)
        let hasher = Argon2idHasher::new();
        let hash = hasher.hash(&plaintext).unwrap();
        
        (plaintext, hash)
    }
}

/// Ingestion service implementation.
pub struct IngestionServiceImpl {
    pipeline: vos_ingest::pipeline::IngestionPipeline,
}

impl IngestionServiceImpl {
    pub fn new(pipeline: vos_ingest::pipeline::IngestionPipeline) -> Self {
        Self { pipeline }
    }
}

#[async_trait]
impl IngestionService for IngestionServiceImpl {
    async fn ingest_file(&self, project_id: &str, path: &str) -> Result<usize> {
        // This would need access to vault_root - simplified for now
        Err(Error::Internal("Not implemented".into()))
    }

    async fn ingest_project(&self, project_id: &str) -> Result<usize> {
        Err(Error::Internal("Not implemented".into()))
    }

    async fn delete_source(&self, project_id: &str, path: &str) -> Result<usize> {
        Err(Error::Internal("Not implemented".into()))
    }

    async fn queue_depth(&self) -> Result<usize> {
        Ok(0)
    }
}

/// Search service implementation.
pub struct SearchServiceImpl {
    repo: SqlxSearchRepository,
}

impl SearchServiceImpl {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: SqlxSearchRepository::new(pool),
        }
    }
}

#[async_trait]
impl SearchService for SearchServiceImpl {
    async fn search(&self, request: SearchRequest, claims: &TokenClaims) -> Result<SearchResponse> {
        self.repo.search(&request, claims).await
    }

    async fn get_chunk(&self, chunk_id: &str, claims: &TokenClaims) -> Result<Option<Chunk>> {
        self.repo.get_chunk_with_context(chunk_id, claims).await
    }
}

/// Task service implementation.
pub struct TaskServiceImpl {
    repo: SqlxTaskRepository,
}

impl TaskServiceImpl {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: SqlxTaskRepository::new(pool),
        }
    }
}

#[async_trait]
impl TaskService for TaskServiceImpl {
    async fn create_task(&self, request: CreateTaskRequest) -> Result<Task> {
        let now = Utc::now();
        let task = Task {
            id: Ulid::generate().to_string(),
            project_id: request.project_id,
            title: request.title,
            description: request.description,
            status: request.status.unwrap_or(TaskStatus::Open).as_str().to_string(),
            priority: request.priority.map(|p| p.0).unwrap_or(3),
            assignee_type: request.assignee_type.map(|a| a.as_str().to_string()),
            assignee_id: request.assignee_id,
            due_date: request.due_date,
            tags: request.tags.map(|t| serde_json::to_string(&t).unwrap()),
            metadata: request.metadata.map(|m| m.to_string()),
            created_at: now,
            updated_at: now,
            completed_at: None,
        };
        self.repo.create(&task).await
    }

    async fn get_task(&self, id: &str) -> Result<Option<Task>> {
        self.repo.get(id).await
    }

    async fn update_task(&self, id: &str, request: UpdateTaskRequest) -> Result<Task> {
        let mut task = self.repo.get(id).await?
            .ok_or_else(|| Error::NotFound("Task not found".into()))?;

        if let Some(title) = request.title {
            task.title = title;
        }
        if let Some(description) = request.description {
            task.description = Some(description);
        }
        if let Some(status) = request.status {
            task.status = status.as_str().to_string();
        }
        if let Some(priority) = request.priority {
            task.priority = priority.0;
        }
        if let Some(assignee_type) = request.assignee_type {
            task.assignee_type = Some(assignee_type.as_str().to_string());
        }
        if let Some(assignee_id) = request.assignee_id {
            task.assignee_id = Some(assignee_id);
        }
        if let Some(due_date) = request.due_date {
            task.due_date = Some(due_date);
        }
        if let Some(tags) = request.tags {
            task.tags = Some(serde_json::to_string(&tags)?);
        }
        if let Some(metadata) = request.metadata {
            task.metadata = Some(metadata.to_string());
        }

        task.updated_at = Utc::now();
        if task.status == "done" && task.completed_at.is_none() {
            task.completed_at = Some(Utc::now());
        }

        self.repo.update(&task).await
    }

    async fn delete_task(&self, id: &str) -> Result<bool> {
        self.repo.delete(id).await
    }

    async fn list_tasks(&self, filters: TaskFilters, limit: usize, offset: usize) -> Result<Vec<Task>> {
        self.repo.list(&filters, limit, offset).await
    }

    async fn poll_tasks(&self, assignee_type: AssigneeType, assignee_id: &str, since: Option<chrono::DateTime<chrono::Utc>>, limit: usize) -> Result<Vec<Task>> {
        self.repo.list_by_assignee(assignee_type, assignee_id, since, limit).await
    }
}

/// Spec service implementation.
pub struct SpecServiceImpl {
    repo: SqlxSpecRepository,
}

impl SpecServiceImpl {
    pub fn new(pool: SqlitePool, vault_root: PathBuf) -> Self {
        Self {
            repo: SqlxSpecRepository::new(pool, vault_root),
        }
    }
}

#[async_trait]
impl SpecService for SpecServiceImpl {
    async fn create_spec(&self, request: CreateSpecRequest) -> Result<SpecResponse> {
        self.repo.create(&request).await
    }

    async fn update_spec(&self, project_id: &str, path: &str, request: UpdateSpecRequest) -> Result<SpecResponse> {
        self.repo.update(project_id, path, &request).await
    }

    async fn delete_spec(&self, project_id: &str, path: &str) -> Result<bool> {
        self.repo.delete(project_id, path).await
    }

    async fn get_spec(&self, project_id: &str, path: &str) -> Result<Option<SpecResponse>> {
        self.repo.get(project_id, path).await
    }

    async fn list_specs(&self, project_id: &str, prefix: Option<&str>) -> Result<Vec<SpecResponse>> {
        self.repo.list(project_id, prefix).await
    }
}

/// Attachment service implementation.
pub struct AttachmentServiceImpl {
    repo: SqlxAttachmentRepository,
}

impl AttachmentServiceImpl {
    pub fn new(pool: SqlitePool, vault_root: PathBuf) -> Self {
        Self {
            repo: SqlxAttachmentRepository::new(pool, vault_root),
        }
    }
}

#[async_trait]
impl AttachmentService for AttachmentServiceImpl {
    async fn upload_attachment(&self, project_id: &str, path: &str, content: &[u8], mime_type: Option<&str>) -> Result<AttachmentMeta> {
        self.repo.upload(project_id, path, content, mime_type).await
    }

    async fn download_attachment(&self, project_id: &str, path: &str) -> Result<Option<Vec<u8>>> {
        self.repo.download(project_id, path).await
    }

    async fn delete_attachment(&self, project_id: &str, path: &str) -> Result<bool> {
        self.repo.delete(project_id, path).await
    }

    async fn get_attachment_meta(&self, project_id: &str, path: &str) -> Result<Option<AttachmentMeta>> {
        self.repo.get_meta(project_id, path).await
    }

    async fn list_attachments(&self, project_id: &str, prefix: Option<&str>) -> Result<Vec<AttachmentMeta>> {
        self.repo.list(project_id, prefix).await
    }
}

/// Status service implementation.
pub struct StatusServiceImpl {
    repo: SqlxStatusRepository,
}

impl StatusServiceImpl {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            repo: SqlxStatusRepository::new(pool),
        }
    }
}

#[async_trait]
impl StatusService for StatusServiceImpl {
    async fn health(&self) -> Result<HealthResponse> {
        self.repo.health().await
    }

    async fn status(&self) -> Result<StatusResponse> {
        self.repo.status().await
    }
}