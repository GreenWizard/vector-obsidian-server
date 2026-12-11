//! Ingestion pipeline: watcher, chunker, embedder, indexer.

pub mod chunker;
pub mod embedder;
pub mod link_extractor;
pub mod pipeline;
pub mod watcher;