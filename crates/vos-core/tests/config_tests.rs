//! Contract tests for configuration.

use vos_core::config::*;
use figment::providers::Toml;
use std::path::PathBuf;

#[test]
fn config_defaults_match_spec() {
    let config = Config::default();

    // Server
    assert_eq!(config.server.host, "0.0.0.0");
    assert_eq!(config.server.port, 8080);

    // Database
    assert_eq!(config.database.path, PathBuf::from("/var/lib/vector-obsidian-server/kb.db"));

    // Vault
    assert_eq!(config.vault.root, PathBuf::from("/home/user/vault"));

    // Embeddings
    assert_eq!(config.embeddings.model_path, PathBuf::from("/opt/vector-obsidian-server/models/paraphrase-multilingual-MiniLM-L6-v2-int8.onnx"));
    assert_eq!(config.embeddings.tokenizer_path, PathBuf::from("/opt/vector-obsidian-server/models/tokenizer.json"));
    assert_eq!(config.embeddings.dimension, 384);
    assert_eq!(config.embeddings.num_threads, 1);

    // Ingest
    assert_eq!(config.ingest.chunk_target_tokens, 256);
    assert_eq!(config.ingest.chunk_overlap_tokens, 32);
    assert_eq!(config.ingest.debounce_ms, 500);

    // Auth
    assert_eq!(config.auth.token_ttl_default_days, 90);
    assert_eq!(config.auth.argon2_memory_kib, 65536);
    assert_eq!(config.auth.argon2_iterations, 3);
    assert_eq!(config.auth.argon2_parallelism, 4);

    // Logging
    assert_eq!(config.logging.level, "info");
    assert!(config.logging.json);
}

#[test]
fn config_serialization_roundtrip() {
    let config = Config::default();
    let toml = toml::to_string(&config).unwrap();
    let parsed: Config = toml::from_str(&toml).unwrap();

    assert_eq!(config.server.port, parsed.server.port);
    assert_eq!(config.database.path, parsed.database.path);
    assert_eq!(config.embeddings.dimension, parsed.embeddings.dimension);
    assert_eq!(config.ingest.chunk_target_tokens, parsed.ingest.chunk_target_tokens);
    assert_eq!(config.auth.token_ttl_default_days, parsed.auth.token_ttl_default_days);
}

#[test]
fn config_env_override() {
    use figment::{Figment, providers::{Env, Format}};
    use std::env;

    unsafe {
        env::set_var("VOS_SERVER__PORT", "9090");
        env::set_var("VOS_DATABASE__PATH", "/custom/path.db");
        env::set_var("VOS_EMBEDDINGS__DIMENSION", "768");
    }

    let figment = Figment::new()
        .merge(Toml::file("config.toml")) // won't exist, uses defaults
        .merge(Env::prefixed("VOS_").split("__"));

    let config: Config = figment.extract().unwrap();

    assert_eq!(config.server.port, 9090);
    assert_eq!(config.database.path, PathBuf::from("/custom/path.db"));
    assert_eq!(config.embeddings.dimension, 768);

    unsafe {
        env::remove_var("VOS_SERVER__PORT");
        env::remove_var("VOS_DATABASE__PATH");
        env::remove_var("VOS_EMBEDDINGS__DIMENSION");
    }
}