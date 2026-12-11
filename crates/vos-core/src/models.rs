//! Domain models for vector-obsidian-server.
//!
//! These are the core data structures that represent the system's entities.
//! All models use ULIDs for IDs (time-sortable, URL-safe).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use ulid::Ulid;
use uuid::Uuid;

/// Generate a new ULID.
pub fn new_id() -> String {
    Ulid::generate().to_string()
}

/// Generate a new UUID v7 (time-ordered).
pub fn new_uuid() -> String {
    Uuid::now_v7().to_string()
}

/// Project represents a knowledge vault.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub vault_path: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Request to create a project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateProjectRequest {
    pub name: String,
    pub description: Option<String>,
    pub vault_path: String,
}

/// API token with hashed storage.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ApiToken {
    pub id: String,
    pub token_hash: String,
    pub token_prefix: String,
    pub name: Option<String>,
    pub scopes: String, // JSON array: ["read", "write", "admin"]
    pub project_ids: Option<String>, // JSON array or null for global
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Token scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Read,
    Write,
    Admin,
}

impl Scope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Write => "write",
            Scope::Admin => "admin",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "read" => Some(Scope::Read),
            "write" => Some(Scope::Write),
            "admin" => Some(Scope::Admin),
            _ => None,
        }
    }
}

/// Request to create a token (CLI only).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTokenRequest {
    pub name: String,
    pub scopes: Vec<Scope>,
    pub ttl_days: Option<u64>,
    pub project_ids: Option<Vec<String>>,
}

/// Token response (without hash).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenResponse {
    pub id: String,
    pub token_prefix: String,
    pub name: Option<String>,
    pub scopes: Vec<Scope>,
    pub project_ids: Option<Vec<String>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

/// Validated token claims for request context.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenClaims {
    pub token_id: String,
    pub scopes: Vec<Scope>,
    pub project_ids: Option<Vec<String>>, // None = global access
}

/// Knowledge chunk (vector + metadata).
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Chunk {
    pub id: String,
    pub project_id: String,
    pub source_path: String,
    pub source_hash: String,
    pub chunk_idx: i32,
    pub chunk_text: String,
    pub heading_path: Option<String>,
    pub frontmatter: Option<String>, // JSON
    pub tags: Option<String>, // JSON array
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Chunk with similarity score (for search results).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoredChunk {
    pub chunk: Chunk,
    pub score: f32,
    pub rank: usize,
}

/// Wikilink between chunks.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ChunkLink {
    pub id: String,
    pub source_chunk_id: String,
    pub target_path: String,
    pub target_heading: Option<String>,
    pub link_text: Option<String>,
    pub resolved_chunk_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Task status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Open,
    InProgress,
    Review,
    Done,
    Blocked,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Open => "open",
            TaskStatus::InProgress => "in_progress",
            TaskStatus::Review => "review",
            TaskStatus::Done => "done",
            TaskStatus::Blocked => "blocked",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "open" => Some(TaskStatus::Open),
            "in_progress" => Some(TaskStatus::InProgress),
            "review" => Some(TaskStatus::Review),
            "done" => Some(TaskStatus::Done),
            "blocked" => Some(TaskStatus::Blocked),
            _ => None,
        }
    }
}

/// Task priority (1=highest, 4=lowest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPriority(pub i32);

impl TaskPriority {
    pub const HIGH: TaskPriority = TaskPriority(1);
    pub const MEDIUM: TaskPriority = TaskPriority(2);
    pub const LOW: TaskPriority = TaskPriority(3);
    pub const NONE: TaskPriority = TaskPriority(4);

    pub fn new(p: i32) -> Option<Self> {
        if (1..=4).contains(&p) { Some(TaskPriority(p)) } else { None }
    }
}

/// Task assignee type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssigneeType {
    Human,
    Agent,
}

impl AssigneeType {
    pub fn as_str(&self) -> &'static str {
        match self {
            AssigneeType::Human => "human",
            AssigneeType::Agent => "agent",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "human" => Some(AssigneeType::Human),
            "agent" => Some(AssigneeType::Agent),
            _ => None,
        }
    }
}

/// Task model.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub description: Option<String>,
    pub status: String, // TaskStatus as string
    pub priority: i32,
    pub assignee_type: Option<String>, // AssigneeType as string
    pub assignee_id: Option<String>,
    pub due_date: Option<DateTime<Utc>>,
    pub tags: Option<String>, // JSON array
    pub metadata: Option<String>, // JSON
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

/// Request to create a task.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTaskRequest {
    pub project_id: String,
    pub title: String,
    pub description: Option<String>,
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
    pub assignee_type: Option<AssigneeType>,
    pub assignee_id: Option<String>,
    pub due_date: Option<DateTime<Utc>>,
    pub tags: Option<Vec<String>>,
    pub metadata: Option<serde_json::Value>,
}

/// Request to update a task.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateTaskRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<TaskStatus>,
    pub priority: Option<TaskPriority>,
    pub assignee_type: Option<AssigneeType>,
    pub assignee_id: Option<String>,
    pub due_date: Option<DateTime<Utc>>,
    pub tags: Option<Vec<String>>,
    pub metadata: Option<serde_json::Value>,
}

/// Task filters for listing.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskFilters {
    pub project_ids: Option<Vec<String>>,
    pub assignee_type: Option<AssigneeType>,
    pub assignee_id: Option<String>,
    pub status: Option<TaskStatus>,
    pub tags: Option<Vec<String>>,
    pub since: Option<DateTime<Utc>>,
}

/// Spec (Markdown file) model for API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spec {
    pub project_id: String,
    pub path: String,
    pub content: String,
    pub frontmatter: Option<serde_json::Value>,
}

/// Request to create/update a spec.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateSpecRequest {
    pub project_id: String,
    pub path: String,
    pub content: String,
    pub frontmatter: Option<serde_json::Value>,
}

/// Request to update a spec.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateSpecRequest {
    pub content: Option<String>,
    pub frontmatter: Option<serde_json::Value>,
}

/// Spec response with parsed frontmatter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpecResponse {
    pub project_id: String,
    pub path: String,
    pub content: String,
    pub frontmatter: Option<serde_json::Value>,
    pub size: usize,
    pub modified_at: DateTime<Utc>,
}

/// Attachment metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentMeta {
    pub project_id: String,
    pub path: String,
    pub size: u64,
    pub mime_type: Option<String>,
    pub modified_at: DateTime<Utc>,
}

/// Search request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    pub project_ids: Option<Vec<String>>,
    pub limit: Option<usize>,
}

/// Search result item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub chunk_id: String,
    pub project_id: String,
    pub source_path: String,
    pub heading_path: Option<String>,
    pub chunk_text: String,
    pub score: f32,
    pub chunk_idx: i32,
    pub tags: Option<Vec<String>>,
}

/// Search response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResponse {
    pub results: Vec<SearchResult>,
    pub total: usize,
    pub query_time_ms: u64,
}

/// Server status response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    pub version: String,
    pub uptime_seconds: u64,
    pub total_projects: i64,
    pub total_chunks: i64,
    pub total_tasks: i64,
    pub queue_depth: usize,
    pub db_size_bytes: i64,
}

/// Health check response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub timestamp: DateTime<Utc>,
}

/// Frontmatter schema (validated on spec create/update).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Frontmatter {
    #[serde(rename = "title")]
    pub title: String,
    #[serde(rename = "tags")]
    pub tags: Vec<String>,
    #[serde(rename = "date", skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(rename = "aliases", skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    #[serde(rename = "status", skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(rename = "project", skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(flatten)]
    pub extra: std::collections::HashMap<String, serde_json::Value>,
}

impl Frontmatter {
    /// Validate required fields.
    pub fn validate(&self) -> crate::Result<()> {
        if self.title.trim().is_empty() {
            return Err(crate::Error::Validation("Frontmatter 'title' is required".into()));
        }
        if self.tags.is_empty() {
            return Err(crate::Error::Validation("Frontmatter 'tags' is required (at least one)".into()));
        }
        Ok(())
    }
}