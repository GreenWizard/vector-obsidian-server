//! Domain models (database rows and API bodies).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::FromRow;
use sqlx::types::Json;

/// New ULID (time-sortable, URL-safe).
pub fn new_id() -> String {
    ulid::Ulid::generate().to_string()
}

/// Deserialize a field that distinguishes "absent" (`None`) from explicit `null` (`Some(None)`),
/// so PATCH requests can clear nullable columns.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

// ---------------------------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub vault_path: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// `vault_path` defaults to `{vault.root}/{name}` and must lie inside `vault.root`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreateProjectRequest {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub vault_path: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------------------------

/// Token scopes, hierarchical: `admin` > `write` > `read`. `write` covers search, tasks and files.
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

    /// Whether a token holding `self` satisfies `required`.
    pub fn satisfies(&self, required: Scope) -> bool {
        match required {
            Scope::Read => true,
            Scope::Write => matches!(self, Scope::Write | Scope::Admin),
            Scope::Admin => matches!(self, Scope::Admin),
        }
    }
}

impl std::str::FromStr for Scope {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "read" => Ok(Scope::Read),
            "write" => Ok(Scope::Write),
            "admin" => Ok(Scope::Admin),
            other => Err(format!("invalid scope '{other}' (expected read, write or admin)")),
        }
    }
}

impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Stored API token. Serializes without the hash.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ApiToken {
    pub id: String,
    #[serde(skip_serializing)]
    pub token_hash: String,
    pub token_prefix: String,
    pub name: Option<String>,
    pub scopes: Json<Vec<Scope>>,
    /// `None` = all projects.
    pub project_ids: Option<Json<Vec<String>>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct CreateTokenRequest {
    pub name: String,
    pub scopes: Vec<Scope>,
    /// `None` = configured default, `Some(0)` = never expires.
    pub ttl_days: Option<u64>,
    pub project_ids: Option<Vec<String>>,
}

/// Verified token, attached to the request.
#[derive(Debug, Clone)]
pub struct TokenClaims {
    pub token_id: String,
    pub scopes: Vec<Scope>,
    /// `None` = all projects.
    pub project_ids: Option<Vec<String>>,
}

// ---------------------------------------------------------------------------------------------
// Tasks
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum TaskStatus {
    Open,
    InProgress,
    Review,
    Done,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum AssigneeType {
    Human,
    Agent,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub description: Option<String>,
    pub status: TaskStatus,
    /// 1 = highest … 4 = lowest.
    pub priority: i32,
    pub assignee_type: Option<AssigneeType>,
    pub assignee_id: Option<String>,
    pub due_date: Option<DateTime<Utc>>,
    pub tags: Option<Json<Vec<String>>>,
    pub metadata: Option<Json<serde_json::Value>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateTaskRequest {
    pub project_id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<TaskStatus>,
    #[serde(default)]
    pub priority: Option<i32>,
    #[serde(default)]
    pub assignee_type: Option<AssigneeType>,
    #[serde(default)]
    pub assignee_id: Option<String>,
    #[serde(default)]
    pub due_date: Option<DateTime<Utc>>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
}

/// PATCH body. Absent fields are kept; `null` clears a nullable field.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateTaskRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub status: Option<TaskStatus>,
    #[serde(default)]
    pub priority: Option<i32>,
    #[serde(default, deserialize_with = "nullable")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    pub assignee_type: Option<Option<AssigneeType>>,
    #[serde(default, deserialize_with = "nullable")]
    pub assignee_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    pub due_date: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "nullable")]
    pub tags: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "nullable")]
    pub metadata: Option<Option<serde_json::Value>>,
}

#[derive(Debug, Clone, Default)]
pub struct TaskFilters {
    /// `None` = all projects; `Some(empty)` matches nothing.
    pub project_ids: Option<Vec<String>>,
    pub assignee_type: Option<AssigneeType>,
    pub assignee_id: Option<String>,
    pub status: Option<TaskStatus>,
    /// All of these tags must be present.
    pub tags: Vec<String>,
    /// Polling cursor: tasks changed after `(since, since_id)`, oldest change first.
    pub since: Option<DateTime<Utc>>,
    pub since_id: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

// ---------------------------------------------------------------------------------------------
// Specs & attachments
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct CreateSpecRequest {
    pub project_id: String,
    pub path: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub frontmatter: Option<serde_json::Value>,
}

/// PUT body; `project_id` may also come from the query string.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateSpecRequest {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub frontmatter: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpecResponse {
    pub project_id: String,
    pub path: String,
    /// Markdown body without the frontmatter block.
    pub content: String,
    pub frontmatter: Option<serde_json::Value>,
    pub size: u64,
    pub modified_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AttachmentMeta {
    pub project_id: String,
    /// Relative to the project's `attachments/` folder.
    pub path: String,
    pub size: u64,
    pub mime_type: Option<String>,
    pub modified_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct SearchRequest {
    pub query: String,
    #[serde(default)]
    pub project_ids: Option<Vec<String>>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub chunk_id: String,
    pub project_id: String,
    pub source_path: String,
    pub heading_path: Option<String>,
    pub chunk_idx: i32,
    pub chunk_text: String,
    pub tags: Vec<String>,
    /// Reciprocal Rank Fusion score.
    pub score: f32,
    /// Wikilinks and embeds in this chunk, resolved at query time.
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Link {
    /// Target as written: `note`, `folder/note`, `image.png`.
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
    /// `![[…]]` embed rather than a `[[…]]` link.
    pub embed: bool,
    /// The note it resolves to (`None` for attachments and missing notes).
    pub resolved: Option<LinkTarget>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LinkTarget {
    pub source_path: String,
    pub heading_path: Option<String>,
    pub chunk_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResponse {
    pub results: Vec<SearchResult>,
    pub total: usize,
    pub query_time_ms: u64,
}

// ---------------------------------------------------------------------------------------------
// System
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct StatusResponse {
    pub version: String,
    pub uptime_seconds: u64,
    pub total_projects: i64,
    pub total_chunks: i64,
    pub total_tasks: i64,
    pub queue_depth: usize,
    pub db_size_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthResponse {
    pub status: String,
    pub timestamp: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_parsing_and_hierarchy() {
        assert_eq!("write".parse::<Scope>(), Ok(Scope::Write));
        assert!("tasks:write".parse::<Scope>().is_err());
        assert!(Scope::Admin.satisfies(Scope::Write));
        assert!(Scope::Write.satisfies(Scope::Read));
        assert!(!Scope::Write.satisfies(Scope::Admin));
        assert!(!Scope::Read.satisfies(Scope::Write));
    }

    #[test]
    fn patch_distinguishes_absent_from_null() {
        let req: UpdateTaskRequest = serde_json::from_str(r#"{"assignee_id": null, "title": "x"}"#).unwrap();
        assert_eq!(req.assignee_id, Some(None));
        assert_eq!(req.description, None);
        assert_eq!(req.title.as_deref(), Some("x"));
        let req: UpdateTaskRequest = serde_json::from_str(r#"{"assignee_id": "pi"}"#).unwrap();
        assert_eq!(req.assignee_id, Some(Some("pi".to_string())));
    }
}
