//! Ingestion pipeline: watcher, chunker, embedder, indexer.

pub mod chunker;
pub mod embedder;
pub mod link_extractor;
pub mod pipeline;
pub mod watcher;

// Re-export key types
pub use chunker::{Chunker, ChunkerConfig, ChunkSegment, DefaultChunker};
pub use embedder::{OrtEmbedder};
pub use link_extractor::{WikilinkExtractor, LinkExtractor};
pub use pipeline::{IngestionPipeline, PipelineConfig};
pub use watcher::{FileWatcher, create_project_watcher};
