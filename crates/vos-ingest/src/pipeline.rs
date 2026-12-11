//! Ingestion pipeline: read → frontmatter/tags → chunk → embed → persist chunks + wikilinks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tracing::{debug, info, warn};
use vos_core::config::IngestConfig;
use vos_core::{Error, Result};

use crate::chunker::Chunker;
use crate::embedder::EmbeddingService;
use crate::markdown;

/// Summary of a full project (re-)index.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct IngestReport {
    /// Files whose content changed and were re-chunked.
    pub files_indexed: usize,
    /// Files skipped because their content hash was unchanged.
    pub files_unchanged: usize,
    /// Files that failed to ingest (logged).
    pub files_failed: usize,
    /// Chunks written.
    pub chunks: usize,
    /// Sources removed because their file no longer exists.
    pub sources_removed: usize,
}

/// What ingesting one file did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOutcome {
    /// Re-chunked; number of chunks written.
    Indexed(usize),
    /// Content hash unchanged, or not an indexable note.
    Unchanged,
    /// The file no longer exists; number of chunks removed.
    Removed(usize),
}

/// Ingestion pipeline. Use it through the [`crate::IngestQueue`], which serialises writes.
pub struct IngestionPipeline {
    pool: SqlitePool,
    chunker: Chunker,
    embedder: Arc<dyn EmbeddingService>,
}

impl IngestionPipeline {
    pub fn new(pool: SqlitePool, embedder: Arc<dyn EmbeddingService>, config: &IngestConfig) -> Self {
        let chunker = Chunker::new(config.chunk_target_tokens, config.chunk_overlap_tokens);
        Self { pool, chunker, embedder }
    }

    /// Ingest one vault-relative file of a project. A missing file removes its chunks.
    pub async fn ingest_file(&self, project_id: &str, project_root: &Path, relative_path: &str) -> Result<FileOutcome> {
        let rel = normalize_rel(relative_path);
        if !markdown::is_indexable(Path::new(&rel)) {
            return Ok(FileOutcome::Unchanged);
        }
        let full_path = project_root.join(&rel);
        let content = match tokio::fs::read(&full_path).await {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(FileOutcome::Removed(self.delete_path(project_id, &rel).await?));
            }
            Err(e) => return Err(Error::Ingestion(format!("failed to read {}: {e}", full_path.display()))),
        };

        let source_hash = sha256_hex(content.as_bytes());
        let unchanged: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM chunks WHERE project_id = ? AND source_path = ? AND source_hash = ? LIMIT 1",
        )
        .bind(project_id)
        .bind(&rel)
        .bind(&source_hash)
        .fetch_optional(&self.pool)
        .await?;
        if unchanged.is_some() {
            debug!(project_id, path = %rel, "unchanged, skipping");
            return Ok(FileOutcome::Unchanged);
        }

        // Frontmatter = Properties. Vault files are indexed even when their frontmatter is
        // missing or invalid; the strict schema applies to writes through the API.
        let (frontmatter, body) = match markdown::parse_document(&content) {
            Ok(parsed) => parsed,
            Err(e) => {
                warn!(project_id, path = %rel, error = %e, "unparseable frontmatter; indexing body only");
                (None, markdown::split_frontmatter(&content).1.to_string())
            }
        };
        let fm_tags = frontmatter.as_ref().map(markdown::frontmatter_tags).unwrap_or_default();
        let note = file_stem(&rel);
        let title = frontmatter
            .as_ref()
            .and_then(|fm| fm.get("title").and_then(|t| t.as_str()).map(str::to_string))
            .unwrap_or_else(|| note.clone());
        let mut names = vec![title.clone()];
        names.extend(frontmatter.as_ref().map(|fm| markdown::string_list(fm, "aliases")).unwrap_or_default());
        markdown::dedup_preserving_order(&mut names);
        let aliases_json = serde_json::to_string(&names)?;
        let frontmatter_json = frontmatter.as_ref().map(serde_json::to_string).transpose()?;

        let count = |text: &str| self.embedder.count_tokens(text);
        let segments = self.chunker.chunk(&body, &count);

        // Embedding input carries document title and section context.
        let inputs: Vec<String> = segments
            .iter()
            .map(|s| match &s.heading_path {
                Some(h) => format!("{title}\n{h}\n{}", s.text),
                None => format!("{title}\n{}", s.text),
            })
            .collect();
        let input_refs: Vec<&str> = inputs.iter().map(String::as_str).collect();
        let embeddings = self.embedder.embed_batch(&input_refs).await?;
        if embeddings.len() != segments.len() {
            return Err(Error::Embedding("embedder returned wrong number of vectors".into()));
        }

        let now = Utc::now();
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM chunks WHERE project_id = ? AND source_path = ?")
            .bind(project_id)
            .bind(&rel)
            .execute(&mut *tx)
            .await?;

        for (segment, embedding) in segments.iter().zip(&embeddings) {
            let chunk_id = chunk_id(project_id, &rel, segment.chunk_idx, &sha256_hex(segment.text.as_bytes()));
            // Tags and links of the chunk's own content (the overlap belongs to the previous chunk).
            let own = segment.own_text();
            let mut tags = fm_tags.clone();
            tags.extend(markdown::inline_tags(own));
            markdown::dedup_preserving_order(&mut tags);
            let tags_json = if tags.is_empty() { None } else { Some(serde_json::to_string(&tags)?) };

            sqlx::query(
                r#"INSERT INTO chunks (id, project_id, source_path, note, source_hash, chunk_idx, chunk_text, heading_path,
                                       frontmatter, tags, aliases, embedding, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
            )
            .bind(&chunk_id)
            .bind(project_id)
            .bind(&rel)
            .bind(note.to_lowercase())
            .bind(&source_hash)
            .bind(segment.chunk_idx)
            .bind(&segment.text)
            .bind(&segment.heading_path)
            .bind(&frontmatter_json)
            .bind(&tags_json)
            .bind(&aliases_json)
            .bind(embedding_to_blob(embedding))
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;

            for (n, link) in markdown::wikilinks(own, &rel).into_iter().enumerate() {
                sqlx::query(
                    r#"INSERT INTO chunk_links (id, source_chunk_id, target_path, target_heading, link_text, embed, created_at)
                       VALUES (?, ?, ?, ?, ?, ?, ?)"#,
                )
                .bind(format!("{chunk_id}-{n}"))
                .bind(&chunk_id)
                .bind(&link.target)
                .bind(&link.heading)
                .bind(&link.alias)
                .bind(link.embed)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;

        info!(project_id, path = %rel, chunks = segments.len(), "ingested");
        Ok(FileOutcome::Indexed(segments.len()))
    }

    /// Remove the chunks (and outgoing links) of a source file, or of every source below a
    /// folder. Returns the number of chunks removed.
    pub async fn delete_path(&self, project_id: &str, relative_path: &str) -> Result<usize> {
        let rel = normalize_rel(relative_path);
        let rel = rel.trim_end_matches('/');
        if rel.is_empty() {
            return Ok(0);
        }
        // `path/` ≤ source < `path0` ('0' follows '/') selects everything below the folder, via the index.
        let deleted = sqlx::query(
            "DELETE FROM chunks WHERE project_id = ?1
               AND (source_path = ?2 OR (source_path >= ?2 || '/' AND source_path < ?2 || '0'))",
        )
        .bind(project_id)
        .bind(rel)
        .execute(&self.pool)
        .await?
        .rows_affected() as usize;
        if deleted > 0 {
            info!(project_id, path = rel, chunks = deleted, "removed from index");
        }
        Ok(deleted)
    }

    /// (Re-)index every note of a project and drop chunks of files that no longer exist.
    pub async fn ingest_project(&self, project_id: &str, project_root: &Path) -> Result<IngestReport> {
        let root = project_root.to_path_buf();
        let files = tokio::task::spawn_blocking(move || list_markdown_files(&root))
            .await
            .map_err(|e| Error::Ingestion(format!("directory walk failed: {e}")))??;

        let mut report = IngestReport::default();
        for rel in &files {
            match self.ingest_file(project_id, project_root, rel).await {
                Ok(FileOutcome::Indexed(n)) => {
                    report.files_indexed += 1;
                    report.chunks += n;
                }
                Ok(FileOutcome::Unchanged | FileOutcome::Removed(_)) => report.files_unchanged += 1,
                Err(e) => {
                    report.files_failed += 1;
                    warn!(project_id, path = %rel, error = %e, "ingest failed");
                }
            }
        }

        let indexed: Vec<String> = sqlx::query_scalar("SELECT DISTINCT source_path FROM chunks WHERE project_id = ?")
            .bind(project_id)
            .fetch_all(&self.pool)
            .await?;
        let on_disk: std::collections::HashSet<&String> = files.iter().collect();
        for source in indexed.iter().filter(|s| !on_disk.contains(s)) {
            self.delete_path(project_id, source).await?;
            report.sources_removed += 1;
        }
        info!(project_id, ?report, "project indexed");
        Ok(report)
    }
}

/// Recursively list indexable notes (vault-relative, `/`-separated).
pub fn list_markdown_files(root: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if !root.exists() {
        return Ok(out);
    }
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                if markdown::is_watchable_dir(rel) {
                    stack.push(path);
                }
            } else if file_type.is_file() && markdown::is_indexable(rel) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Stable chunk id: SHA256(project_id, source_path, chunk_idx, chunk content hash).
pub fn chunk_id(project_id: &str, source_path: &str, chunk_idx: i32, chunk_hash: &str) -> String {
    sha256_hex(format!("{project_id}\0{source_path}\0{chunk_idx}\0{chunk_hash}").as_bytes())
}

/// Little-endian f32 blob, the format sqlite-vec expects.
pub fn embedding_to_blob(embedding: &[f32]) -> Vec<u8> {
    bytemuck::cast_slice(embedding).to_vec()
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn normalize_rel(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").trim_start_matches('/').to_string()
}

fn file_stem(rel: &str) -> String {
    Path::new(rel).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_ids_are_stable_and_distinct() {
        let a = chunk_id("p1", "a.md", 0, "h");
        assert_eq!(a, chunk_id("p1", "a.md", 0, "h"));
        assert_ne!(a, chunk_id("p2", "a.md", 0, "h"));
        assert_ne!(a, chunk_id("p1", "a.md", 1, "h"));
        assert_eq!(a.len(), 64);
    }

    #[test]
    fn lists_only_indexable_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for p in ["a.md", "notes/b.md", ".obsidian/c.md", "attachments/d.md", "canvas/e.canvas", "notes/f.txt"] {
            let full = root.join(p);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, "x").unwrap();
        }
        assert_eq!(list_markdown_files(root).unwrap(), vec!["a.md", "notes/b.md"]);
    }

    #[test]
    fn embedding_blob_is_little_endian_f32() {
        let blob = embedding_to_blob(&[1.0, -2.0]);
        assert_eq!(blob.len(), 8);
        assert_eq!(&blob[..4], &1.0f32.to_le_bytes());
    }
}
