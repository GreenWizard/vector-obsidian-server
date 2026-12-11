//! SQLx repository implementations.

use crate::state::AppState;
use vos_core::models::*;
use std::path::PathBuf;
use vos_core::repositories::*;
use vos_core::{Error, Result};
use sqlx::SqlitePool;
use async_trait::async_trait;
use ulid::Ulid;
use chrono::Utc;

/// SQLx project repository.
pub struct SqlxProjectRepository {
    pool: SqlitePool,
}

impl SqlxProjectRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ProjectRepository for SqlxProjectRepository {
    async fn create(&self, project: &Project) -> Result<Project> {
        sqlx::query(
            r#"INSERT INTO projects (id, name, description, vault_path, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?)"#
        )
        .bind(&project.id)
        .bind(&project.name)
        .bind(&project.description)
        .bind(&project.vault_path)
        .bind(project.created_at)
        .bind(project.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(project.clone())
    }

    async fn get(&self, id: &str) -> Result<Option<Project>> {
        let project = sqlx::query_as::<_, Project>(
            "SELECT * FROM projects WHERE id = ?"
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(project)
    }

    async fn list(&self) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>(
            "SELECT * FROM projects ORDER BY created_at DESC"
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(projects)
    }

    async fn delete(&self, id: &str) -> Result<bool> {
        let result = sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    async fn update_vault_path(&self, id: &str, vault_path: &str) -> Result<Option<Project>> {
        let now = Utc::now();
        sqlx::query(
            "UPDATE projects SET vault_path = ?, updated_at = ? WHERE id = ?"
        )
        .bind(vault_path)
        .bind(now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        self.get(id).await
    }
}

/// SQLx token repository.
pub struct SqlxTokenRepository {
    pool: SqlitePool,
}

impl SqlxTokenRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl TokenRepository for SqlxTokenRepository {
    async fn create(&self, token: &ApiToken) -> Result<ApiToken> {
        sqlx::query(
            r#"INSERT INTO api_tokens (id, token_hash, token_prefix, name, scopes, project_ids, expires_at, created_at, last_used_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"#
        )
        .bind(&token.id)
        .bind(&token.token_hash)
        .bind(&token.token_prefix)
        .bind(&token.name)
        .bind(&token.scopes)
        .bind(&token.project_ids)
        .bind(token.expires_at)
        .bind(token.created_at)
        .bind(token.last_used_at)
        .execute(&self.pool)
        .await?;
        Ok(token.clone())
    }

    async fn get_by_prefix(&self, prefix: &str) -> Result<Option<ApiToken>> {
        let token = sqlx::query_as::<_, ApiToken>(
            "SELECT * FROM api_tokens WHERE token_prefix = ?"
        )
        .bind(prefix)
        .fetch_optional(&self.pool)
        .await?;
        Ok(token)
    }

    async fn get_by_id(&self, id: &str) -> Result<Option<ApiToken>> {
        let token = sqlx::query_as::<_, ApiToken>(
            "SELECT * FROM api_tokens WHERE id = ?"
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(token)
    }

    async fn list(&self) -> Result<Vec<ApiToken>> {
        let tokens = sqlx::query_as::<_, ApiToken>(
            "SELECT * FROM api_tokens ORDER BY created_at DESC"
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(tokens)
    }

    async fn delete(&self, id: &str) -> Result<bool> {
        let result = sqlx::query("DELETE FROM api_tokens WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    async fn update_last_used(&self, id: &str) -> Result<()> {
        let now = Utc::now();
        sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

/// SQLx chunk repository.
pub struct SqlxChunkRepository {
    pool: SqlitePool,
}

impl SqlxChunkRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ChunkRepository for SqlxChunkRepository {
    async fn upsert(&self, chunk: &Chunk) -> Result<Chunk> {
        sqlx::query(
            r#"INSERT OR REPLACE INTO chunks (id, project_id, source_path, source_hash, chunk_idx, chunk_text, heading_path, frontmatter, tags, embedding, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#
        )
        .bind(&chunk.id)
        .bind(&chunk.project_id)
        .bind(&chunk.source_path)
        .bind(&chunk.source_hash)
        .bind(chunk.chunk_idx)
        .bind(&chunk.chunk_text)
        .bind(&chunk.heading_path)
        .bind(&chunk.frontmatter)
        .bind(&chunk.tags)
        .bind(&chunk.embedding)
        .bind(chunk.created_at)
        .bind(chunk.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(chunk.clone())
    }

    async fn upsert_batch(&self, chunks: &[Chunk]) -> Result<usize> {
        let mut tx = self.pool.begin().await?;
        for chunk in chunks {
            sqlx::query(
                r#"INSERT OR REPLACE INTO chunks (id, project_id, source_path, source_hash, chunk_idx, chunk_text, heading_path, frontmatter, tags, embedding, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#
            )
            .bind(&chunk.id)
            .bind(&chunk.project_id)
            .bind(&chunk.source_path)
            .bind(&chunk.source_hash)
            .bind(chunk.chunk_idx)
            .bind(&chunk.chunk_text)
            .bind(&chunk.heading_path)
            .bind(&chunk.frontmatter)
            .bind(&chunk.tags)
            .bind(&chunk.embedding)
            .bind(chunk.created_at)
            .bind(chunk.updated_at)
            .execute(tx.as_mut())
            .await?;
        }
        tx.commit().await?;
        Ok(chunks.len())
    }

    async fn get(&self, id: &str) -> Result<Option<Chunk>> {
        let chunk = sqlx::query_as::<_, Chunk>(
            "SELECT * FROM chunks WHERE id = ?"
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(chunk)
    }

    async fn delete_by_source(&self, project_id: &str, source_path: &str) -> Result<usize> {
        let result = sqlx::query(
            "DELETE FROM chunks WHERE project_id = ? AND source_path = ?"
        )
        .bind(project_id)
        .bind(source_path)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() as usize)
    }

    async fn delete_by_project(&self, project_id: &str) -> Result<usize> {
        let result = sqlx::query("DELETE FROM chunks WHERE project_id = ?")
            .bind(project_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() as usize)
    }

    async fn list_by_project(&self, project_id: &str, limit: usize, offset: usize) -> Result<Vec<Chunk>> {
        let chunks = sqlx::query_as::<_, Chunk>(
            "SELECT * FROM chunks WHERE project_id = ? ORDER BY chunk_idx LIMIT ? OFFSET ?"
        )
        .bind(project_id)
        .bind(limit as i64)
        .bind(offset as i64)
        .fetch_all(&self.pool)
        .await?;
        Ok(chunks)
    }

    async fn count_by_project(&self, project_id: &str) -> Result<i64> {
        let count = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM chunks WHERE project_id = ?"
        )
        .bind(project_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(count)
    }
}

/// SQLx chunk link repository.
pub struct SqlxChunkLinkRepository {
    pool: SqlitePool,
}

impl SqlxChunkLinkRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ChunkLinkRepository for SqlxChunkLinkRepository {
    async fn upsert(&self, link: &ChunkLink) -> Result<ChunkLink> {
        sqlx::query(
            r#"INSERT OR REPLACE INTO chunk_links (id, source_chunk_id, target_path, target_heading, link_text, resolved_chunk_id, created_at)
               VALUES (?, ?, ?, ?, ?, ?, ?)"#
        )
        .bind(&link.id)
        .bind(&link.source_chunk_id)
        .bind(&link.target_path)
        .bind(&link.target_heading)
        .bind(&link.link_text)
        .bind(&link.resolved_chunk_id)
        .bind(link.created_at)
        .execute(&self.pool)
        .await?;
        Ok(link.clone())
    }

    async fn upsert_batch(&self, links: &[ChunkLink]) -> Result<usize> {
        let mut tx = self.pool.begin().await?;
        for link in links {
            sqlx::query(
                r#"INSERT OR REPLACE INTO chunk_links (id, source_chunk_id, target_path, target_heading, link_text, resolved_chunk_id, created_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?)"#
            )
            .bind(&link.id)
            .bind(&link.source_chunk_id)
            .bind(&link.target_path)
            .bind(&link.target_heading)
            .bind(&link.link_text)
            .bind(&link.resolved_chunk_id)
            .bind(link.created_at)
            .execute(tx.as_mut())
            .await?;
        }
        tx.commit().await?;
        Ok(links.len())
    }

    async fn delete_by_source_chunk(&self, source_chunk_id: &str) -> Result<usize> {
        let result = sqlx::query("DELETE FROM chunk_links WHERE source_chunk_id = ?")
            .bind(source_chunk_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() as usize)
    }

    async fn get_by_source_chunk(&self, source_chunk_id: &str) -> Result<Vec<ChunkLink>> {
        let links = sqlx::query_as::<_, ChunkLink>(
            "SELECT * FROM chunk_links WHERE source_chunk_id = ?"
        )
        .bind(source_chunk_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(links)
    }

    async fn get_by_target_path(&self, project_id: &str, target_path: &str) -> Result<Vec<ChunkLink>> {
        let links = sqlx::query_as::<_, ChunkLink>(
            r#"SELECT cl.* FROM chunk_links cl
               JOIN chunks c ON cl.source_chunk_id = c.id
               WHERE c.project_id = ? AND cl.target_path = ?"#
        )
        .bind(project_id)
        .bind(target_path)
        .fetch_all(&self.pool)
        .await?;
        Ok(links)
    }

    async fn resolve_unresolved(&self, project_id: &str) -> Result<usize> {
        let mut resolved = 0;
        let links = sqlx::query(
            r#"SELECT cl.id, cl.target_path FROM chunk_links cl
               JOIN chunks c ON cl.source_chunk_id = c.id
               WHERE c.project_id = ? AND cl.resolved_chunk_id IS NULL"#
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;

        for link in links {
            let link_id: String = link.try_get("id")?;
            let target_path: String = link.try_get("target_path")?;

            let target = sqlx::query(
                "SELECT id FROM chunks WHERE project_id = ? AND source_path = ? ORDER BY chunk_idx LIMIT 1"
            )
            .bind(project_id)
            .bind(&target_path)
            .fetch_optional(&self.pool)
            .await?;

            if let Some(row) = target {
                let target_chunk_id: String = row.try_get("id")?;
                sqlx::query("UPDATE chunk_links SET resolved_chunk_id = ? WHERE id = ?")
                    .bind(&target_chunk_id)
                    .bind(&link_id)
                    .execute(&self.pool)
                    .await?;
                resolved += 1;
            }
        }

        Ok(resolved)
    }
}

/// SQLx task repository.
pub struct SqlxTaskRepository {
    pool: SqlitePool,
}

impl SqlxTaskRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl TaskRepository for SqlxTaskRepository {
    async fn create(&self, task: &Task) -> Result<Task> {
        sqlx::query(
            r#"INSERT INTO tasks (id, project_id, title, description, status, priority, assignee_type, assignee_id, due_date, tags, metadata, created_at, updated_at, completed_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#
        )
        .bind(&task.id)
        .bind(&task.project_id)
        .bind(&task.title)
        .bind(&task.description)
        .bind(&task.status)
        .bind(task.priority)
        .bind(&task.assignee_type)
        .bind(&task.assignee_id)
        .bind(task.due_date)
        .bind(&task.tags)
        .bind(&task.metadata)
        .bind(task.created_at)
        .bind(task.updated_at)
        .bind(task.completed_at)
        .execute(&self.pool)
        .await?;
        Ok(task.clone())
    }

    async fn get(&self, id: &str) -> Result<Option<Task>> {
        let task = sqlx::query_as::<_, Task>(
            "SELECT * FROM tasks WHERE id = ?"
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(task)
    }

    async fn update(&self, task: &Task) -> Result<Task> {
        let now = Utc::now();
        sqlx::query(
            r#"UPDATE tasks SET title = ?, description = ?, status = ?, priority = ?, assignee_type = ?, assignee_id = ?, due_date = ?, tags = ?, metadata = ?, updated_at = ?, completed_at = ? WHERE id = ?"#
        )
        .bind(&task.title)
        .bind(&task.description)
        .bind(&task.status)
        .bind(task.priority)
        .bind(&task.assignee_type)
        .bind(&task.assignee_id)
        .bind(task.due_date)
        .bind(&task.tags)
        .bind(&task.metadata)
        .bind(now)
        .bind(task.completed_at)
        .bind(&task.id)
        .execute(&self.pool)
        .await?;
        Ok(task.clone())
    }

    async fn delete(&self, id: &str) -> Result<bool> {
        let result = sqlx::query("DELETE FROM tasks WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    async fn list(&self, filters: &vos_core::models::TaskFilters, limit: usize, offset: usize) -> Result<Vec<Task>> {
        let mut query = String::from("SELECT * FROM tasks WHERE 1=1");
        let mut params: Vec<Box<dyn sqlx::Encode<'_, sqlx::Sqlite> + Send + Sync>> = Vec::new();

        if let Some(ref project_ids) = filters.project_ids {
            if !project_ids.is_empty() {
                let placeholders = project_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
                query.push_str(&format!(" AND project_id IN ({})", placeholders));
                for pid in project_ids {
                    params.push(Box::new(pid.clone()));
                }
            }
        }

        if let Some(assignee_type) = filters.assignee_type {
            query.push_str(" AND assignee_type = ?");
            params.push(Box::new(assignee_type.as_str().to_string()));
        }

        if let Some(ref assignee_id) = filters.assignee_id {
            query.push_str(" AND assignee_id = ?");
            params.push(Box::new(assignee_id.clone()));
        }

        if let Some(status) = filters.status {
            query.push_str(" AND status = ?");
            params.push(Box::new(status.as_str().to_string()));
        }

        if let Some(ref tags) = filters.tags {
            if !tags.is_empty() {
                for tag in tags {
                    query.push_str(" AND tags LIKE ?");
                    params.push(Box::new(format!("%{}%", tag)));
                }
            }
        }

        if let Some(since) = filters.since {
            query.push_str(" AND updated_at > ?");
            params.push(Box::new(since));
        }

        query.push_str(" ORDER BY updated_at DESC LIMIT ? OFFSET ?");
        params.push(Box::new(limit as i64));
        params.push(Box::new(offset as i64));

        let mut q = sqlx::query_as::<_, Task>(&query);
        for param in params {
            q = q.bind(param);
        }

        let tasks = q.fetch_all(&self.pool).await?;
        Ok(tasks)
    }

    async fn count(&self, filters: &vos_core::models::TaskFilters) -> Result<i64> {
        let mut query = String::from("SELECT COUNT(*) FROM tasks WHERE 1=1");
        let mut params: Vec<Box<dyn sqlx::Encode<'_, sqlx::Sqlite> + Send + Sync>> = Vec::new();

        if let Some(ref project_ids) = filters.project_ids {
            if !project_ids.is_empty() {
                let placeholders = project_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
                query.push_str(&format!(" AND project_id IN ({})", placeholders));
                for pid in project_ids {
                    params.push(Box::new(pid.clone()));
                }
            }
        }

        if let Some(assignee_type) = filters.assignee_type {
            query.push_str(" AND assignee_type = ?");
            params.push(Box::new(assignee_type.as_str().to_string()));
        }

        if let Some(ref assignee_id) = filters.assignee_id {
            query.push_str(" AND assignee_id = ?");
            params.push(Box::new(assignee_id.clone()));
        }

        if let Some(status) = filters.status {
            query.push_str(" AND status = ?");
            params.push(Box::new(status.as_str().to_string()));
        }

        if let Some(ref tags) = filters.tags {
            if !tags.is_empty() {
                for tag in tags {
                    query.push_str(" AND tags LIKE ?");
                    params.push(Box::new(format!("%{}%", tag)));
                }
            }
        }

        if let Some(since) = filters.since {
            query.push_str(" AND updated_at > ?");
            params.push(Box::new(since));
        }

        let mut q = sqlx::query_scalar::<_, i64>(&query);
        for param in params {
            q = q.bind(param);
        }

        let count = q.fetch_one(&self.pool).await?;
        Ok(count)
    }

    async fn list_by_assignee(&self, assignee_type: vos_core::models::AssigneeType, assignee_id: &str, since: Option<chrono::DateTime<chrono::Utc>>, limit: usize) -> Result<Vec<Task>> {
        let mut query = String::from(
            "SELECT * FROM tasks WHERE assignee_type = ? AND assignee_id = ?"
        );
        let mut params: Vec<Box<dyn sqlx::Encode<'_, sqlx::Sqlite> + Send + Sync>> = vec![
            Box::new(assignee_type.as_str().to_string()),
            Box::new(assignee_id.to_string()),
        ];

        if let Some(since) = since {
            query.push_str(" AND updated_at > ?");
            params.push(Box::new(since));
        }

        query.push_str(" ORDER BY updated_at DESC LIMIT ?");
        params.push(Box::new(limit as i64));

        let mut q = sqlx::query_as::<_, Task>(&query);
        for param in params {
            q = q.bind(param);
        }

        let tasks = q.fetch_all(&self.pool).await?;
        Ok(tasks)
    }

    async fn delete_by_project(&self, project_id: &str) -> Result<usize> {
        let result = sqlx::query("DELETE FROM tasks WHERE project_id = ?")
            .bind(project_id)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected() as usize)
    }
}

/// SQLx search repository (hybrid vector + BM25).
pub struct SqlxSearchRepository {
    pool: SqlitePool,
}

impl SqlxSearchRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl SearchRepository for SqlxSearchRepository {
    async fn search(&self, request: &vos_core::models::SearchRequest, token_claims: &vos_core::models::TokenClaims) -> Result<vos_core::models::SearchResponse> {
        let start = std::time::Instant::now();
        let limit = request.limit.unwrap_or(10).min(100);

        // Build project filter
        let project_filter = match &token_claims.project_ids {
            Some(ids) if !ids.is_empty() => {
                let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
                Some((format!("AND project_id IN ({})", placeholders), ids.clone()))
            }
            None => None,
        };

        // Vector search (requires embedding - placeholder for now)
        let vector_results: Vec<vos_core::models::ScoredChunk> = Vec::new();

        // BM25 search via FTS5
        let bm25_results = self.bm25_search(&request.query, &project_filter, limit).await?;

        // Combine with RRF
        let fused = vos_core::search::RrfFusion::default().fuse(vector_results, bm25_results, 60);

        // Convert to search results
        let results: Vec<vos_core::models::SearchResult> = fused.into_iter().take(limit).map(|sc| {
            vos_core::models::SearchResult {
                chunk_id: sc.chunk.id,
                project_id: sc.chunk.project_id,
                source_path: sc.chunk.source_path,
                heading_path: sc.chunk.heading_path,
                chunk_text: sc.chunk.chunk_text,
                score: sc.score,
                chunk_idx: sc.chunk.chunk_idx,
                tags: sc.chunk.tags.and_then(|t| serde_json::from_str(&t).ok()),
            }
        }).collect();

        Ok(vos_core::models::SearchResponse {
            total: results.len(),
            results,
            query_time_ms: start.elapsed().as_millis() as u64,
        })
    }

    async fn get_chunk_with_context(&self, chunk_id: &str, token_claims: &vos_core::models::TokenClaims) -> Result<Option<Chunk>> {
        let chunk = sqlx::query_as::<_, Chunk>(
            "SELECT * FROM chunks WHERE id = ?"
        )
        .bind(chunk_id)
        .fetch_optional(&self.pool)
        .await?;

        if let Some(ref chunk) = chunk {
            // Check project access
            if let Some(ids) = &token_claims.project_ids {
                if !ids.contains(&chunk.project_id) {
                    return Ok(None);
                }
            }
        }

        Ok(chunk)
    }
}

impl SqlxSearchRepository {
    async fn bm25_search(
        &self,
        query: &str,
        project_filter: &Option<(String, Vec<String>)>,
        limit: usize,
    ) -> Result<Vec<vos_core::models::ScoredChunk>> {
        let mut sql = String::from(
            r#"SELECT c.*, 
               (SELECT rank FROM fts5_rank_matchinfo(chunks_fts)) as bm25_score
               FROM chunks c
               JOIN chunks_fts f ON c.rowid = f.rowid
               WHERE chunks_fts MATCH ?"#
        );

        let mut params: Vec<Box<dyn sqlx::Encode<'_, sqlx::Sqlite> + Send + Sync>> = vec![Box::new(query.to_string())];

        if let Some((filter_sql, ids)) = project_filter {
            sql.push_str(&filter_sql);
            for id in ids {
                params.push(Box::new(id.clone()));
            }
        }

        sql.push_str(" ORDER BY bm25_score DESC LIMIT ?");
        params.push(Box::new(limit as i64));

        // Note: This is simplified - actual FTS5 rank function may differ
        // For now, return empty vec
        Ok(Vec::new())
    }
}

/// SQLx spec repository (file operations).
pub struct SqlxSpecRepository {
    pool: SqlitePool,
    vault_root: PathBuf,
}

impl SqlxSpecRepository {
    pub fn new(pool: SqlitePool, vault_root: PathBuf) -> Self {
        Self { pool, vault_root }
    }

    fn project_vault_path(&self, project_id: &str) -> Option<PathBuf> {
        // In a real implementation, this would look up the project's vault_path
        Some(self.vault_root.join(project_id))
    }
}

#[async_trait]
impl SpecRepository for SqlxSpecRepository {
    async fn create(&self, request: &vos_core::models::CreateSpecRequest) -> Result<vos_core::models::SpecResponse> {
        let project_path = self.project_vault_path(&request.project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let file_path = project_path.join(&request.path);
        if let Some(parent) = file_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        // Build content with frontmatter
        let mut content = String::new();
        if let Some(fm) = &request.frontmatter {
            content.push_str("---\n");
            content.push_str(&serde_json::to_string_pretty(fm)?);
            content.push_str("\n---\n\n");
        }
        content.push_str(&request.content);

        tokio::fs::write(&file_path, &content).await?;

        let meta = tokio::fs::metadata(&file_path).await?;

        Ok(vos_core::models::SpecResponse {
            project_id: request.project_id.clone(),
            path: request.path.clone(),
            content,
            frontmatter: request.frontmatter.clone(),
            size: meta.len() as usize,
            modified_at: meta.modified().unwrap_or(std::time::SystemTime::now()).into(),
        })
    }

    async fn update(&self, project_id: &str, path: &str, request: &vos_core::models::UpdateSpecRequest) -> Result<vos_core::models::SpecResponse> {
        let project_path = self.project_vault_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let file_path = project_path.join(path);
        let existing = tokio::fs::read_to_string(&file_path).await?;

        // Parse existing frontmatter
        let (existing_fm, existing_body) = vos_ingest::pipeline::parse_frontmatter(&existing);
        
        let new_content = request.content.clone().unwrap_or(existing_body);
        let new_fm = request.frontmatter.clone().or(existing_fm);

        let mut content = String::new();
        if let Some(fm) = new_fm {
            content.push_str("---\n");
            content.push_str(&serde_json::to_string_pretty(&fm)?);
            content.push_str("\n---\n\n");
        }
        content.push_str(&new_content);

        tokio::fs::write(&file_path, &content).await?;

        let meta = tokio::fs::metadata(&file_path).await?;

        Ok(vos_core::models::SpecResponse {
            project_id: project_id.to_string(),
            path: path.to_string(),
            content,
            frontmatter: new_fm,
            size: meta.len() as usize,
            modified_at: meta.modified().unwrap_or(std::time::SystemTime::now()).into(),
        })
    }

    async fn delete(&self, project_id: &str, path: &str) -> Result<bool> {
        let project_path = self.project_vault_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let file_path = project_path.join(path);
        let result = tokio::fs::remove_file(&file_path).await;
        Ok(result.is_ok())
    }

    async fn get(&self, project_id: &str, path: &str) -> Result<Option<vos_core::models::SpecResponse>> {
        let project_path = self.project_vault_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let file_path = project_path.join(path);
        let content = match tokio::fs::read_to_string(&file_path).await {
            Ok(c) => c,
            Err(_) => return Ok(None),
        };

        let (frontmatter, body) = vos_ingest::pipeline::parse_frontmatter(&content);
        let meta = tokio::fs::metadata(&file_path).await?;

        Ok(Some(vos_core::models::SpecResponse {
            project_id: project_id.to_string(),
            path: path.to_string(),
            content: body,
            frontmatter,
            size: meta.len() as usize,
            modified_at: meta.modified().unwrap_or(std::time::SystemTime::now()).into(),
        }))
    }

    async fn list(&self, project_id: &str, prefix: Option<&str>) -> Result<Vec<vos_core::models::SpecResponse>> {
        let project_path = self.project_vault_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let mut results = Vec::new();
        let mut entries = tokio::fs::read_dir(&project_path).await?;

        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().map(|e| e == "md").unwrap_or(false) {
                let relative = path.strip_prefix(&project_path).unwrap();
                let relative_str = relative.to_string_lossy().to_string();
                
                if let Some(p) = prefix {
                    if !relative_str.starts_with(p) {
                        continue;
                    }
                }

                if let Ok(Some(spec)) = self.get(project_id, &relative_str).await {
                    results.push(spec);
                }
            }
        }

        Ok(results)
    }
}

/// SQLx attachment repository.
pub struct SqlxAttachmentRepository {
    pool: SqlitePool,
    vault_root: PathBuf,
}

impl SqlxAttachmentRepository {
    pub fn new(pool: SqlitePool, vault_root: PathBuf) -> Self {
        Self { pool, vault_root }
    }

    fn project_attachments_path(&self, project_id: &str) -> Option<PathBuf> {
        Some(self.vault_root.join(project_id).join("attachments"))
    }
}

#[async_trait]
impl AttachmentRepository for SqlxAttachmentRepository {
    async fn upload(&self, project_id: &str, path: &str, content: &[u8], mime_type: Option<&str>) -> Result<vos_core::models::AttachmentMeta> {
        let attach_path = self.project_attachments_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let file_path = attach_path.join(path);
        if let Some(parent) = file_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        tokio::fs::write(&file_path, content).await?;

        let meta = tokio::fs::metadata(&file_path).await?;

        Ok(vos_core::models::AttachmentMeta {
            project_id: project_id.to_string(),
            path: path.to_string(),
            size: meta.len(),
            mime_type: mime_type.map(|s| s.to_string()),
            modified_at: meta.modified().unwrap_or(std::time::SystemTime::now()).into(),
        })
    }

    async fn download(&self, project_id: &str, path: &str) -> Result<Option<Vec<u8>>> {
        let attach_path = self.project_attachments_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let file_path = attach_path.join(path);
        let content = match tokio::fs::read(&file_path).await {
            Ok(c) => c,
            Err(_) => return Ok(None),
        };

        Ok(Some(content))
    }

    async fn delete(&self, project_id: &str, path: &str) -> Result<bool> {
        let attach_path = self.project_attachments_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let file_path = attach_path.join(path);
        let result = tokio::fs::remove_file(&file_path).await;
        Ok(result.is_ok())
    }

    async fn get_meta(&self, project_id: &str, path: &str) -> Result<Option<vos_core::models::AttachmentMeta>> {
        let attach_path = self.project_attachments_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let file_path = attach_path.join(path);
        let meta = match tokio::fs::metadata(&file_path).await {
            Ok(m) => m,
            Err(_) => return Ok(None),
        };

        Ok(Some(vos_core::models::AttachmentMeta {
            project_id: project_id.to_string(),
            path: path.to_string(),
            size: meta.len(),
            mime_type: None,
            modified_at: meta.modified().unwrap_or(std::time::SystemTime::now()).into(),
        }))
    }

    async fn list(&self, project_id: &str, prefix: Option<&str>) -> Result<Vec<vos_core::models::AttachmentMeta>> {
        let attach_path = self.project_attachments_path(project_id)
            .ok_or_else(|| Error::Project("Project not found".into()))?;
        
        let mut results = Vec::new();
        if !attach_path.exists() {
            return Ok(results);
        }

        let mut entries = tokio::fs::read_dir(&attach_path).await?;
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            let relative = path.strip_prefix(&attach_path).unwrap();
            let relative_str = relative.to_string_lossy().to_string();
            
            if let Some(p) = prefix {
                if !relative_str.starts_with(p) {
                    continue;
                }
            }

            if let Ok(Some(meta)) = self.get_meta(project_id, &relative_str).await {
                results.push(meta);
            }
        }

        Ok(results)
    }
}

/// SQLx status repository.
pub struct SqlxStatusRepository {
    pool: SqlitePool,
}

impl SqlxStatusRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl StatusRepository for SqlxStatusRepository {
    async fn health(&self) -> Result<vos_core::models::HealthResponse> {
        // Simple health check - try a query
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        
        Ok(vos_core::models::HealthResponse {
            status: "ok".to_string(),
            timestamp: Utc::now(),
        })
    }

    async fn status(&self) -> Result<vos_core::models::StatusResponse> {
        let total_projects = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM projects")
            .fetch_one(&self.pool)
            .await?;
        
        let total_chunks = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM chunks")
            .fetch_one(&self.pool)
            .await?;
        
        let total_tasks = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM tasks")
            .fetch_one(&self.pool)
            .await?;

        let db_size = sqlx::query_scalar::<_, i64>("PRAGMA page_count * page_size")
            .fetch_one(&self.pool)
            .await?;

        Ok(vos_core::models::StatusResponse {
            version: env!("CARGO_PKG_VERSION").to_string(),
            uptime_seconds: 0, // Would need to track start time
            total_projects,
            total_chunks,
            total_tasks,
            queue_depth: 0,
            db_size_bytes: db_size,
        })
    }
}