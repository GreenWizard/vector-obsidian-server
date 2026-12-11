//! Ingestion: Markdown parsing, chunking, embedding, indexing, file watching.

pub mod chunker;
pub mod embedder;
pub mod markdown;
pub mod pipeline;
pub mod queue;
pub mod watcher;

pub use chunker::{ChunkSegment, Chunker};
pub use embedder::{EmbeddingService, HashEmbedder, OrtEmbedder, build_embedder};
pub use pipeline::{FileOutcome, IngestReport, IngestionPipeline};
pub use queue::{IngestJob, IngestQueue};
pub use watcher::WatchManager;
