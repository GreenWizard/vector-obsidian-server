//! Configuration for vector-obsidian-server.

use figment::{Figment, providers::{Format, Toml, Env}};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Root configuration loaded from TOML + environment variables.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub database: DatabaseConfig,
    #[serde(default)]
    pub vault: VaultConfig,
    #[serde(default)]
    pub embeddings: EmbeddingsConfig,
    #[serde(default)]
    pub ingest: IngestConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
}

impl Config {
    /// Load configuration from `config.toml` and environment variables.
    ///
    /// Environment variables override TOML values with prefix `VOS_`
    /// and double-underscore for nesting (e.g., `VOS_SERVER__PORT=8080`).
    pub fn load() -> crate::Result<Self> {
        let figment = Figment::new()
            .merge(Toml::file("config.toml"))
            .merge(Env::prefixed("VOS_").split("__"));
        Ok(figment.extract()?)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: ServerConfig::default(),
            database: DatabaseConfig::default(),
            vault: VaultConfig::default(),
            embeddings: EmbeddingsConfig::default(),
            ingest: IngestConfig::default(),
            auth: AuthConfig::default(),
            logging: LoggingConfig::default(),
        }
    }
}

/// HTTP server configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ServerConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
}

fn default_host() -> String { "0.0.0.0".into() }
fn default_port() -> u16 { 8080 }

impl Default for ServerConfig {
    fn default() -> Self {
        Self { host: default_host(), port: default_port() }
    }
}

/// Database configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DatabaseConfig {
    #[serde(default = "default_db_path")]
    pub path: PathBuf,
}

fn default_db_path() -> PathBuf { "/var/lib/vector-obsidian-server/kb.db".into() }

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self { path: default_db_path() }
    }
}

/// Vault (file storage) configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct VaultConfig {
    #[serde(default = "default_vault_root")]
    pub root: PathBuf,
}

fn default_vault_root() -> PathBuf { "/home/user/vault".into() }

impl Default for VaultConfig {
    fn default() -> Self {
        Self { root: default_vault_root() }
    }
}

/// Embeddings model configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EmbeddingsConfig {
    #[serde(default = "default_model_path")]
    pub model_path: PathBuf,
    #[serde(default = "default_tokenizer_path")]
    pub tokenizer_path: PathBuf,
    #[serde(default = "default_dimension")]
    pub dimension: usize,
    #[serde(default = "default_num_threads")]
    pub num_threads: usize,
}

fn default_model_path() -> PathBuf { "/opt/vector-obsidian-server/models/paraphrase-multilingual-MiniLM-L6-v2-int8.onnx".into() }
fn default_tokenizer_path() -> PathBuf { "/opt/vector-obsidian-server/models/tokenizer.json".into() }
fn default_dimension() -> usize { 384 }
fn default_num_threads() -> usize { 1 }

impl Default for EmbeddingsConfig {
    fn default() -> Self {
        Self {
            model_path: default_model_path(),
            tokenizer_path: default_tokenizer_path(),
            dimension: default_dimension(),
            num_threads: default_num_threads(),
        }
    }
}

/// Ingestion pipeline configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct IngestConfig {
    #[serde(default = "default_chunk_target")]
    pub chunk_target_tokens: usize,
    #[serde(default = "default_chunk_overlap")]
    pub chunk_overlap_tokens: usize,
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
}

fn default_chunk_target() -> usize { 256 }
fn default_chunk_overlap() -> usize { 32 }
fn default_debounce_ms() -> u64 { 500 }

impl Default for IngestConfig {
    fn default() -> Self {
        Self {
            chunk_target_tokens: default_chunk_target(),
            chunk_overlap_tokens: default_chunk_overlap(),
            debounce_ms: default_debounce_ms(),
        }
    }
}

/// Authentication configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AuthConfig {
    #[serde(default = "default_token_ttl_days")]
    pub token_ttl_default_days: u64,
    #[serde(default = "default_argon2_mem")]
    pub argon2_memory_kib: u32,
    #[serde(default = "default_argon2_iter")]
    pub argon2_iterations: u32,
    #[serde(default = "default_argon2_parallelism")]
    pub argon2_parallelism: u32,
}

fn default_token_ttl_days() -> u64 { 90 }
fn default_argon2_mem() -> u32 { 65536 }
fn default_argon2_iter() -> u32 { 3 }
fn default_argon2_parallelism() -> u32 { 4 }

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            token_ttl_default_days: default_token_ttl_days(),
            argon2_memory_kib: default_argon2_mem(),
            argon2_iterations: default_argon2_iter(),
            argon2_parallelism: default_argon2_parallelism(),
        }
    }
}

/// Logging configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LoggingConfig {
    #[serde(default = "default_log_level")]
    pub level: String,
    #[serde(default = "default_json_logging")]
    pub json: bool,
}

fn default_log_level() -> String { "info".into() }
fn default_json_logging() -> bool { true }

impl Default for LoggingConfig {
    fn default() -> Self {
        Self { level: default_log_level(), json: default_json_logging() }
    }
}