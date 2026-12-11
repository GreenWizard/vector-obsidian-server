//! Configuration: TOML file + `VOS_*` environment overrides (figment).

use figment::{
    Figment,
    providers::{Env, Format, Toml},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Config file locations tried (in order) when no explicit path is given.
pub const DEFAULT_CONFIG_PATHS: &[&str] = &["config.toml", "/etc/vector-obsidian-server/config.toml"];

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub vault: VaultConfig,
    pub embeddings: EmbeddingsConfig,
    pub ingest: IngestConfig,
    pub auth: AuthConfig,
    pub logging: LoggingConfig,
}

impl Config {
    /// Load an explicit TOML file (which must exist) or the first existing entry of
    /// [`DEFAULT_CONFIG_PATHS`], apply `VOS_<SECTION>__<KEY>` overrides, and validate.
    pub fn load_from(path: Option<&Path>) -> crate::Result<Self> {
        let mut figment = Figment::new();
        match path {
            Some(p) if !p.exists() => {
                return Err(crate::Error::Validation(format!("config file not found: {}", p.display())));
            }
            Some(p) => figment = figment.merge(Toml::file(p)),
            None => {
                if let Some(p) = DEFAULT_CONFIG_PATHS.iter().map(Path::new).find(|p| p.exists()) {
                    figment = figment.merge(Toml::file(p));
                }
            }
        }
        let config: Config = figment.merge(Env::prefixed("VOS_").split("__")).extract()?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> crate::Result<()> {
        if self.embeddings.dimension != crate::EMBEDDING_DIM {
            return Err(crate::Error::Validation(format!(
                "embeddings.dimension = {}, but the database schema stores {}-dim vectors",
                self.embeddings.dimension,
                crate::EMBEDDING_DIM
            )));
        }
        if self.ingest.chunk_target_tokens < 16 {
            return Err(crate::Error::Validation("ingest.chunk_target_tokens must be at least 16".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    /// Maximum request body size (attachments, specs) in MiB.
    pub max_body_mb: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self { host: "0.0.0.0".into(), port: 8080, max_body_mb: 50 }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct DatabaseConfig {
    pub path: PathBuf,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self { path: "/var/lib/vector-obsidian-server/kb.db".into() }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct VaultConfig {
    /// Every project folder must live inside this directory.
    pub root: PathBuf,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self { root: "/home/user/vault".into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EmbeddingProvider {
    /// ONNX Runtime sentence-transformers model (production).
    Onnx,
    /// Deterministic feature hashing, no model files. Development and tests only.
    Hash,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct EmbeddingsConfig {
    pub provider: EmbeddingProvider,
    pub model_path: PathBuf,
    pub tokenizer_path: PathBuf,
    /// Path to libonnxruntime (.so/.dylib). Falls back to `ORT_DYLIB_PATH`, then the system library path.
    pub ort_dylib_path: Option<PathBuf>,
    /// Must be 384 (the schema's vector size); checked at startup against the model's output.
    pub dimension: usize,
    pub num_threads: usize,
    /// Model input limit in tokens. Chunks (`ingest.chunk_target_tokens`) plus the title/heading
    /// prefix must fit, so keep it well above the chunk size.
    pub max_seq_len: usize,
}

impl Default for EmbeddingsConfig {
    fn default() -> Self {
        Self {
            provider: EmbeddingProvider::Onnx,
            model_path: "/opt/vector-obsidian-server/models/paraphrase-multilingual-MiniLM-L12-v2-int8.onnx".into(),
            tokenizer_path: "/opt/vector-obsidian-server/models/tokenizer.json".into(),
            ort_dylib_path: None,
            dimension: crate::EMBEDDING_DIM,
            num_threads: 1,
            max_seq_len: 512,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct IngestConfig {
    /// Chunk size in model tokens.
    pub chunk_target_tokens: usize,
    pub chunk_overlap_tokens: usize,
    pub debounce_ms: u64,
}

impl Default for IngestConfig {
    fn default() -> Self {
        Self { chunk_target_tokens: 256, chunk_overlap_tokens: 32, debounce_ms: 500 }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AuthConfig {
    pub token_ttl_default_days: u64,
    pub argon2_memory_kib: u32,
    pub argon2_iterations: u32,
    pub argon2_parallelism: u32,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self { token_ttl_default_days: 90, argon2_memory_kib: 65536, argon2_iterations: 3, argon2_parallelism: 4 }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LoggingConfig {
    pub level: String,
    pub json: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self { level: "info".into(), json: true }
    }
}
