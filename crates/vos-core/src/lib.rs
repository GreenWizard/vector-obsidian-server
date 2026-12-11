//! Shared domain types, configuration and errors for vector-obsidian-server.

pub mod config;
pub mod error;
pub mod models;

pub use config::Config;
pub use error::{Error, Result};
pub use models::*;

/// Dimension of stored embeddings. Fixed by the `chunks_vec` schema (`FLOAT[384]`).
pub const EMBEDDING_DIM: usize = 384;
