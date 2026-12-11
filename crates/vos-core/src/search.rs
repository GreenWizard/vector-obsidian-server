//! Search types and traits.

use async_trait::async_trait;
use crate::{models::*, Result};
use serde::{Deserialize, Serialize};

/// Embedding service trait (ONNX Runtime).
#[async_trait]
pub trait EmbeddingService: Send + Sync {
    /// Generate embedding for a single text.
    async fn embed(&self, text: &str) -> Result<Vec<f32>>;
    /// Generate embeddings for multiple texts (batch).
    async fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>>;
    /// Get embedding dimension.
    fn dimension(&self) -> usize;
}

/// Chunker trait (heading-aware Markdown splitting).
#[async_trait]
pub trait Chunker: Send + Sync {
    /// Chunk Markdown text into segments with heading context.
    fn chunk(&self, markdown: &str, source_path: &str) -> Result<Vec<ChunkSegment>>;
}

/// A chunk segment with heading path.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkSegment {
    pub text: String,
    pub heading_path: Option<String>,
    pub chunk_idx: i32,
    pub token_count: usize,
}

/// Wikilink extractor trait.
#[async_trait]
pub trait LinkExtractor: Send + Sync {
    /// Extract wikilinks from Markdown text.
    fn extract_links(&self, markdown: &str, source_path: &str) -> Vec<ExtractedLink>;
}

/// An extracted wikilink.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedLink {
    pub target_path: String,
    pub target_heading: Option<String>,
    pub link_text: Option<String>,
    pub source_chunk_idx: i32,
}

/// RRF (Reciprocal Rank Fusion) combiner trait.
#[async_trait]
pub trait RankFusion: Send + Sync {
    /// Combine vector and BM25 results using RRF.
    fn fuse(&self, vector_results: Vec<ScoredChunk>, bm25_results: Vec<ScoredChunk>, k: u32) -> Vec<ScoredChunk>;
}

/// Default RRF implementation with k=60.
pub struct RrfFusion {
    pub k: u32,
}

impl Default for RrfFusion {
    fn default() -> Self {
        Self { k: 60 }
    }
}

#[async_trait]
impl RankFusion for RrfFusion {
    fn fuse(&self, mut vector_results: Vec<ScoredChunk>, mut bm25_results: Vec<ScoredChunk>, k: u32) -> Vec<ScoredChunk> {
        use std::collections::HashMap;

        let k = k as f32;
        let mut scores: HashMap<String, f32> = HashMap::new();
        let mut chunk_map: HashMap<String, ScoredChunk> = HashMap::new();

        // Vector results
        for (rank, chunk) in vector_results.drain(..).enumerate() {
            let rrf_score = 1.0 / (k + rank as f32 + 1.0);
            *scores.entry(chunk.chunk.id.clone()).or_insert(0.0) += rrf_score;
            chunk_map.insert(chunk.chunk.id.clone(), chunk);
        }

        // BM25 results
        for (rank, chunk) in bm25_results.drain(..).enumerate() {
            let rrf_score = 1.0 / (k + rank as f32 + 1.0);
            *scores.entry(chunk.chunk.id.clone()).or_insert(0.0) += rrf_score;
            chunk_map.entry(chunk.chunk.id.clone()).or_insert(chunk);
        }

        // Combine and sort by RRF score
        let mut combined: Vec<ScoredChunk> = scores.into_iter()
            .filter_map(|(id, score)| chunk_map.remove(&id).map(|mut c| { c.score = score; c }))
            .collect();

        combined.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

        // Re-rank
        for (rank, chunk) in combined.iter_mut().enumerate() {
            chunk.rank = rank + 1;
        }

        combined
    }
}

/// Search query builder trait (for constructing SQL).
#[async_trait]
pub trait SearchQueryBuilder: Send + Sync {
    fn build_vector_search(&self, embedding: &[f32], project_ids: &[String], limit: usize) -> String;
    fn build_bm25_search(&self, query: &str, project_ids: &[String], limit: usize) -> String;
    fn build_hybrid_search(&self, query: &str, embedding: &[f32], project_ids: &[String], limit: usize) -> String;
}