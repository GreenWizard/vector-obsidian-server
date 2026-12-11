//! Ingestion pipeline: chunking, embedding, linking, and persistence.

use crate::{OrtEmbedder, WikilinkExtractor};
use vos_core::{Chunker, LinkExtractor, Result, Error};
use bytes::Bytes;
use bytemuck;
use sqlx::Row;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs;
use ulid::Ulid;
use uuid::Uuid;
use chrono::Utc;
use sha2::{Sha256, Digest};
use tracing::{info, warn, debug};

/// Ingestion pipeline configuration.
#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub chunk_target_tokens: usize,
    pub chunk_overlap_tokens: usize,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            chunk_target_tokens: 256,
            chunk_overlap_tokens: 32,
        }
    }
}

/// Ingestion pipeline.
pub struct IngestionPipeline {
    pool: Arc<SqlitePool>,
    chunker: Box<dyn Chunker + Send + Sync>,
    embedder: OrtEmbedder,
    link_extractor: WikilinkExtractor,
    config: PipelineConfig,
}

impl IngestionPipeline {
    pub fn new(
        pool: Arc<SqlitePool>,
        chunker: Box<dyn Chunker + Send + Sync>,
        embedder: OrtEmbedder,
        link_extractor: WikilinkExtractor,
        config: PipelineConfig,
    ) -> Self {
        Self {
            pool,
            chunker,
            embedder,
            link_extractor,
            config,
        }
    }

    /// Ingest a single Markdown file.
    pub async fn ingest_file(&self, project_id: &str, vault_root: &Path, relative_path: &str) -> Result<usize> {
        let full_path = vault_root.join(relative_path);
        let content = fs::read_to_string(&full_path).await
            .map_err(|e| Error::Ingestion(format!("Failed to read file: {e}")))?;

        // Compute source hash
        let source_hash = compute_hash(&content);

        // Check if file already ingested with same hash
        let existing = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM chunks WHERE project_id = ? AND source_path = ? AND source_hash = ?"
        )
        .bind(project_id)
        .bind(relative_path)
        .bind(&source_hash)
        .fetch_one(self.pool.as_ref())
        .await?;

        if existing > 0 {
            debug!("File unchanged, skipping: {}", relative_path);
            return Ok(0);
        }

        // Delete existing chunks for this source
        self.delete_source(project_id, relative_path).await?;

        // Parse frontmatter
        let (frontmatter, markdown_body) = parse_frontmatter(&content);

        // Chunk the markdown
        let segments = self.chunker.chunk(&markdown_body, relative_path)?;

        // Extract links
        let links = self.link_extractor.extract_links(&markdown_body, relative_path);

        // Generate embeddings for all chunks
        let texts: Vec<String> = segments.iter().map(|s| s.text.clone()).collect();
        let embedder = self.embedder.clone();
        // Clone segments for later use in the loop
        let segments_for_loop = segments.clone();
        let embeddings = tokio::task::spawn_blocking(move || {
            let text_refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
            embedder.embed_batch(&text_refs)
        }).await.map_err(|e| Error::Ingestion(format!("Embedding task failed: {e}")))??;

        // Insert chunks and links in transaction
        let mut tx = self.pool.begin().await?;

        for (idx, (segment, embedding)) in segments_for_loop.into_iter().zip(embeddings.into_iter()).enumerate() {
            let chunk_id = Ulid::generate().to_string();
            let now = Utc::now();

            // Insert chunk
            sqlx::query(
                r#"INSERT INTO chunks (id, project_id, source_path, source_hash, chunk_idx, chunk_text, heading_path, frontmatter, tags, embedding, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#
            )
            .bind(&chunk_id)
            .bind(project_id)
            .bind(relative_path)
            .bind(&source_hash)
            .bind(idx as i32)
            .bind(&segment.text)
            .bind(&segment.heading_path)
            .bind(&frontmatter)
            .bind(&segment_tags(&frontmatter))
            .bind(&serde_json::to_vec(&embedding).unwrap())
            .bind(now)
            .bind(now)
            .execute(tx.as_mut())
            .await?;

            // Insert links for this chunk
            for link in &links {
                if link.source_chunk_idx == idx as i32 {
                    let link_id = Ulid::generate().to_string();
                    sqlx::query(
                        r#"INSERT INTO chunk_links (id, source_chunk_id, target_path, target_heading, link_text, created_at)
                           VALUES (?, ?, ?, ?, ?, ?)"#
                    )
                    .bind(&link_id)
                    .bind(&chunk_id)
                    .bind(&link.target_path)
                    .bind(&link.target_heading)
                    .bind(&link.link_text)
                    .bind(now)
                    .execute(tx.as_mut())
                    .await?;
                }
            }
        }

        tx.commit().await?;

        let chunk_count = segments.len();
        info!("Ingested {} chunks from {}", chunk_count, relative_path);
        Ok(chunk_count)
    }

    /// Delete all chunks for a source file.
    pub async fn delete_source(&self, project_id: &str, relative_path: &str) -> Result<usize> {
        let deleted = sqlx::query(
            "DELETE FROM chunks WHERE project_id = ? AND source_path = ?"
        )
        .bind(project_id)
        .bind(relative_path)
        .execute(self.pool.as_ref())
        .await?
        .rows_affected() as usize;

        if deleted > 0 {
            info!("Deleted {} chunks for {}", deleted, relative_path);
        }
        Ok(deleted)
    }

    /// Ingest all Markdown files in a project.
    pub async fn ingest_project(&self, project_id: &str, vault_root: &Path) -> Result<usize> {
        let mut total_chunks = 0;
        let mut entries = fs::read_dir(vault_root).await?;

        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().map(|e| e == "md").unwrap_or(false) {
                if let Ok(relative) = path.strip_prefix(vault_root) {
                    let relative_str = relative.to_string_lossy().to_string();
                    total_chunks += self.ingest_file(project_id, vault_root, &relative_str).await?;
                }
            } else if path.is_dir() {
                // Recursively process subdirectories
                total_chunks += self.ingest_dir(project_id, vault_root, &path).await?;
            }
        }

        Ok(total_chunks)
    }

    async fn ingest_dir(&self, project_id: &str, vault_root: &Path, dir: &Path) -> Result<usize> {
        let mut total = 0;
        let mut stack = vec![dir.to_path_buf()];
        
        while let Some(current_dir) = stack.pop() {
            let mut entries = fs::read_dir(&current_dir).await?;
            
            while let Some(entry) = entries.next_entry().await? {
                let path = entry.path();
                if path.extension().map(|e| e == "md").unwrap_or(false) {
                    if let Ok(relative) = path.strip_prefix(vault_root) {
                        total += self.ingest_file(project_id, vault_root, &relative.to_string_lossy()).await?;
                    }
                } else if path.is_dir() {
                    stack.push(path);
                }
            }
        }

        Ok(total)
    }

    /// Resolve unresolved wikilinks.
    pub async fn resolve_links(&self, project_id: &str) -> Result<usize> {
        let links = sqlx::query(
            r#"SELECT cl.id, cl.target_path FROM chunk_links cl
               JOIN chunks c ON cl.source_chunk_id = c.id
               WHERE c.project_id = ? AND cl.resolved_chunk_id IS NULL"#
        )
        .bind(project_id)
        .fetch_all(self.pool.as_ref())
        .await?;

        let mut resolved = 0;
        for link in links {
            let link_id: String = link.try_get(0)?;
            let target_path: String = link.try_get(1)?;

            // Try to find target chunk
            let target = sqlx::query(
                "SELECT id FROM chunks WHERE project_id = ? AND source_path = ? ORDER BY chunk_idx LIMIT 1"
            )
            .bind(project_id)
            .bind(&target_path)
            .fetch_optional(self.pool.as_ref())
            .await?;

            if let Some(row) = target {
                let target_chunk_id: String = row.try_get(0)?;
                sqlx::query("UPDATE chunk_links SET resolved_chunk_id = ? WHERE id = ?")
                    .bind(&target_chunk_id)
                    .bind(&link_id)
                    .execute(self.pool.as_ref())
                    .await?;
                resolved += 1;
            }
        }

        info!("Resolved {} links for project {}", resolved, project_id);
        Ok(resolved)
    }
}

/// Compute SHA256 hash of content.
fn compute_hash(content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    format!("sha256:{:x}", hasher.finalize())
}

/// Parse frontmatter from Markdown content.
pub fn parse_frontmatter(content: &str) -> (Option<String>, String) {
    if content.starts_with("---") {
        if let Some(end) = content[3..].find("---") {
            let frontmatter_str = &content[3..3 + end];
            let body = &content[3 + end + 3..];
            return (Some(frontmatter_str.trim().to_string()), body.trim_start().to_string());
        }
    }
    (None, content.to_string())
}

/// Extract tags from frontmatter.
fn segment_tags(frontmatter: &Option<String>) -> Option<String> {
    if let Some(fm) = frontmatter {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(fm) {
            if let Some(tags) = value.get("tags") {
                return Some(tags.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn test_parse_frontmatter() {
        let content = "---\ntitle: Test\ntags: [a, b]\n---\n\nBody";
        let (fm, body) = parse_frontmatter(content);
        assert!(fm.is_some());
        assert_eq!(body, "Body");
    }

    #[tokio::test]
    async fn test_compute_hash() {
        let hash1 = compute_hash("test");
        let hash2 = compute_hash("test");
        let hash3 = compute_hash("different");
        assert_eq!(hash1, hash2);
        assert_ne!(hash1, hash3);
        assert!(hash1.starts_with("sha256:"));
    }
}